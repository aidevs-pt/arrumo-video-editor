use std::{
    future::Future,
    io::{self, Cursor, Read},
    pin::pin,
    sync::{
        Arc, Condvar, Mutex, OnceLock, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use serde_json::Value;
use wasmtime::{
    Config, Engine, Store, StoreLimits, StoreLimitsBuilder, Trap, UpdateDeadline,
    component::{Component, Linker, ResourceTable},
};
use wasmtime_wasi::{FsPerms, WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView};

use crate::{
    PluginActionScope, WorkspaceStore, because, because_copied,
    plugin_action_jobs::Claim,
    plugin_activity::{CallOutcome, PluginCall},
    plugin_files::{MAX_OPEN, Over, Scratch},
    plugin_schema::PluginSandbox,
    plugin_store::StoreView,
};

const MAX_COMPONENT_BYTES: u64 = 4 * 1024 * 1024;
pub const MAX_PLUGIN_IO_BYTES: usize = 64 * 1024;

/// What one call of a plugin's backend may use.
struct Limits {
    memory_bytes: usize,
    /// Work, counted the same on every computer.
    fuel: u64,
    /// The guest's own time on the clock, for what fuel does not count. Time it spends waiting
    /// for the app is not part of it.
    time: Duration,
}

/// Every plugin gets these, unless its manifest declares a sandbox.
const LIMITS: Limits = Limits {
    memory_bytes: 16 * 1024 * 1024,
    fuel: 5_000_000,
    time: Duration::from_secs(5),
};

impl Limits {
    /// A backend that declares a sandbox is bounded by the memory and time it declares, which a
    /// creator can read. It has no work budget: one cannot be put in such words, and the budget
    /// of the others ends real work long before any time limit does.
    fn declared(sandbox: &PluginSandbox) -> Self {
        let limits = sandbox.limits.as_ref();
        Self {
            memory_bytes: limits
                .and_then(|limits| limits.memory_mib)
                .map_or(LIMITS.memory_bytes, |mib| mib as usize * 1024 * 1024),
            fuel: u64::MAX,
            time: limits
                .and_then(|limits| limits.seconds)
                .map_or(LIMITS.time, |seconds| Duration::from_secs(seconds.into())),
        }
    }
}

/// What the app hands a guest for one call, beyond its input. Each part is there only when the
/// plugin's manifest declares it and, where a creator is asked, the creator granted it.
#[derive(Default)]
struct Granted {
    context: Option<String>,
    store: Option<StoreView>,
    files: Option<Scratch>,
}

impl WorkspaceStore {
    pub fn invoke_plugin_component(&self, plugin_id: &str, input: &Value) -> io::Result<Value> {
        self.invoke_plugin(plugin_id, None, input, None, None)
    }

    pub fn invoke_plugin_in_workspace(
        &self,
        plugin_id: &str,
        workspace_id: i64,
        input: &Value,
    ) -> io::Result<Value> {
        self.invoke_plugin(plugin_id, Some(workspace_id), input, None, None)
    }

    pub(crate) fn invoke_plugin(
        &self,
        plugin_id: &str,
        workspace_id: Option<i64>,
        input: &Value,
        action: Option<(&str, Option<&str>)>,
        claim: Option<Claim<'_>>,
    ) -> io::Result<Value> {
        let tx = self
            .0
            .unchecked_transaction()
            .map_err(because("Could not read plugin invocation state"))?;
        if !self
            .plugin_is_active(plugin_id)
            .map_err(because_copied("Could not read plugin invocation state"))?
        {
            return Err(io::Error::other("This plugin is turned off"));
        }
        let package =
            self.resolve_plugin_package(plugin_id, action.and_then(|(_, digest)| digest))?;
        let package_sha256 = package.sha256;
        let manifest = package.manifest;
        let input = if let Some((action_id, _)) = action {
            let action = manifest
                .actions
                .as_ref()
                .and_then(|actions| actions.iter().find(|action| action.id == action_id))
                .ok_or_else(|| io::Error::other("Plugin action is not declared"))?;
            if (action.scope == PluginActionScope::Workspace) != workspace_id.is_some() {
                return Err(io::Error::other("Plugin action requires a different scope"));
            }
            if let Some(workspace_id) = workspace_id {
                tx.query_row(
                    "SELECT id FROM workspaces WHERE id = ?1",
                    [workspace_id],
                    |_| Ok(()),
                )
                .map_err(because("Plugin action workspace unavailable"))?;
            }
            serde_json::to_string(&serde_json::json!({"action": action_id, "input": input}))
        } else {
            if manifest.actions.is_some() {
                return Err(io::Error::other(
                    "Invoke plugins that declare actions by action ID",
                ));
            }
            serde_json::to_string(input)
        }
        .map_err(because("Could not encode plugin input"))?;
        let context = if let Some(workspace_id) = workspace_id
            && manifest.backend_requests_workspace_context()
            && self.plugin_context_granted(plugin_id, workspace_id)?
        {
            let value = self
                .workspace_context(workspace_id)
                .map_err(because("Could not read granted workspace context"))?;
            let encoded = serde_json::to_string(&value)
                .map_err(because("Could not encode granted workspace context"))?;
            if encoded.len() > MAX_PLUGIN_IO_BYTES {
                return Err(io::Error::other(
                    "Workspace context exceeds the plugin transfer limit",
                ));
            }
            Some(encoded)
        } else {
            None
        };
        tx.commit()
            .map_err(because("Could not read plugin invocation state"))?;
        let backend = manifest
            .code
            .and_then(|code| code.backend)
            .ok_or_else(|| io::Error::other("Plugin has no backend component"))?;
        let mut archive = zip::ZipArchive::new(Cursor::new(package.bytes))
            .map_err(because("Installed plugin ZIP invalid"))?;
        let entry = archive
            .by_name(&backend.component)
            .map_err(because("Plugin backend component unavailable"))?;
        if !entry.is_file() || entry.size() > MAX_COMPONENT_BYTES {
            return Err(io::Error::other(
                "Plugin backend component exceeds the size limit",
            ));
        }
        let mut component = Vec::new();
        entry
            .take(MAX_COMPONENT_BYTES + 1)
            .read_to_end(&mut component)
            .map_err(because("Could not read plugin backend component"))?;
        let sandbox = backend.sandbox.as_ref();
        let limits = sandbox.map_or(LIMITS, Limits::declared);
        let store = sandbox
            .and_then(|sandbox| sandbox.store.as_ref())
            .map(|_| self.plugin_store_view(plugin_id, workspace_id))
            .transpose()?;
        let files = sandbox
            .map(|sandbox| self.plugin_scratch(plugin_id, workspace_id, sandbox))
            .transpose()?
            .flatten();
        let folder = files.clone();
        let started = Instant::now();
        // Looked at from this thread, which has the database, while the call runs on its own.
        // A look that fails says nothing about the call, which goes on within its limits.
        let mut wanted = || {
            self.plugin_package_runs(plugin_id, &package_sha256)
                .unwrap_or(true)
                && claim.is_none_or(|claim| self.hold_plugin_job_claim(claim).unwrap_or(true))
        };
        // What the call changed in its store is kept only now that it has answered.
        let ended = execute_component(
            &component,
            &input,
            Granted {
                context,
                store,
                files,
            },
            &limits,
            granted_imports,
            &mut wanted,
        )
        .and_then(|answer| {
            if let Some(view) = &answer.store {
                self.keep_plugin_store(plugin_id, &package_sha256, workspace_id, view, claim)?;
            }
            Ok(answer)
        });
        self.forget_what_an_outlived_package_left(plugin_id, &package_sha256, folder.as_ref());
        // A call that failed as its plugin was taken from under it was stopped by that: its
        // folder was removed while it wrote, before it was told to stop.
        let outlived = matches!(&ended, Err(stopped) if stopped.outcome == CallOutcome::Failed)
            && !self
                .plugin_package_runs(plugin_id, &package_sha256)
                .unwrap_or(true);
        self.record_plugin_call(&PluginCall {
            plugin_id,
            package_sha256: &package_sha256,
            workspace_id,
            action_id: action.map(|(id, _)| id),
            outcome: match &ended {
                Ok(_) => CallOutcome::Answered,
                Err(_) if outlived => CallOutcome::Unwanted,
                Err(stopped) => stopped.outcome,
            },
            took: started.elapsed(),
            input_bytes: input.len(),
            output_bytes: ended.as_ref().ok().map(|answer| answer.bytes),
        });
        Ok(ended?.value)
    }
}

/// What a guest answered, how long the answer was as it wrote it, and its store as it left it.
#[derive(Debug)]
struct Answer {
    value: Value,
    bytes: usize,
    store: Option<StoreView>,
}

/// A call that gave no answer.
#[derive(Debug)]
struct Stopped {
    outcome: CallOutcome,
    error: io::Error,
    /// The plugin took its folder over its size, so the folder is emptied.
    overfilled: bool,
}

impl From<Over> for Stopped {
    fn from(over: Over) -> Self {
        Self {
            outcome: CallOutcome::OutOfDisk,
            error: io::Error::other(match over {
                Over::Folder => {
                    "Plugin filled its folder: the call was stopped and the folder emptied"
                }
                Over::Disk => "The disk is almost full: the plugin was stopped",
            }),
            overfilled: over == Over::Folder,
        }
    }
}

impl std::fmt::Display for Stopped {
    fn fmt(&self, text: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.error.fmt(text)
    }
}

impl From<io::Error> for Stopped {
    fn from(error: io::Error) -> Self {
        Self {
            outcome: CallOutcome::Failed,
            error,
            overfilled: false,
        }
    }
}

impl From<Stopped> for io::Error {
    fn from(stopped: Stopped) -> Self {
        stopped.error
    }
}

struct GuestState {
    limits: StoreLimits,
    context: Option<String>,
    store: Option<StoreView>,
    time: Arc<GuestTime>,
    /// What WASI gives the guest: its folder and nothing else. Unused without `files`.
    wasi: WasiCtx,
    /// The files and streams the guest holds open.
    open: ResourceTable,
}

impl WasiView for GuestState {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.open,
        }
    }
}

/// How much of its time a guest has used. Shared between the guest's state, which counts what
/// it waited for the app, and the wait for its answer, which a running call keeps borrowed.
struct GuestTime {
    limit: Duration,
    started: Instant,
    waited_nanos: AtomicU64,
    /// Set by the thread that asked for the call once the call is no longer wanted.
    unwanted: Arc<AtomicBool>,
}

impl GuestTime {
    fn of(limit: Duration, unwanted: Arc<AtomicBool>) -> Arc<Self> {
        Arc::new(Self {
            limit,
            started: Instant::now(),
            waited_nanos: AtomicU64::new(0),
            unwanted,
        })
    }

    fn unwanted(&self) -> bool {
        self.unwanted.load(Ordering::Relaxed)
    }

    fn left(&self) -> Duration {
        let waited = Duration::from_nanos(self.waited_nanos.load(Ordering::Relaxed));
        self.limit
            .saturating_sub(self.started.elapsed().saturating_sub(waited))
    }

    fn waited(&self, time: Duration) {
        let nanos = u64::try_from(time.as_nanos()).unwrap_or(u64::MAX);
        self.waited_nanos.fetch_add(nanos, Ordering::Relaxed);
    }
}

/// Runs what an import of the app does for a guest. The time it takes is the app's, so a
/// request or a render the guest waits for does not use up the guest's own time.
fn for_the_guest<T>(state: &mut GuestState, work: impl FnOnce(&mut GuestState) -> T) -> T {
    let began = Instant::now();
    let result = work(state);
    state.time.waited(began.elapsed());
    result
}

fn out_of_time() -> Stopped {
    Stopped {
        outcome: CallOutcome::OutOfTime,
        error: io::Error::other("Plugin ran longer than its time limit"),
        overfilled: false,
    }
}

fn unwanted() -> Stopped {
    Stopped {
        outcome: CallOutcome::Unwanted,
        error: io::Error::other("The plugin call was stopped before it finished"),
        overfilled: false,
    }
}

/// How often a running call looks at whether it is still wanted and at its folder's size.
const LOOK_EVERY: Duration = Duration::from_millis(250);
/// How often the thread that asked for a call asks whether the call is still wanted.
const ASK_EVERY: Duration = Duration::from_secs(1);

/// Waits for `call` while the guest has time left, is still wanted and has its folder within
/// its size, and drops it otherwise.
///
/// The engine's deadline interrupts a guest that is computing. It cannot reach one that waits
/// inside an import, which is no code of the guest's: dropping the call does.
async fn within<T>(
    time: &GuestTime,
    files: Option<&Scratch>,
    call: impl Future<Output = Result<T, Stopped>>,
) -> Result<T, Stopped> {
    let mut call = pin!(call);
    loop {
        let wait = time.left().min(LOOK_EVERY);
        if let Ok(ended) = tokio::time::timeout(wait, &mut call).await {
            return ended;
        }
        // Not yet, if the guest waited for the app meanwhile or this was only a look.
        if time.left().is_zero() {
            return Err(out_of_time());
        }
        if time.unwanted() {
            return Err(unwanted());
        }
        if let Some(files) = files
            && let Some(over) = files.over()?
        {
            return Err(over.into());
        }
    }
}

/// What a backend with a folder may import of WASI 0.2: files, and what an ordinary program
/// imports whether it uses it or not. Each is given nothing but the folder: no environment, no
/// arguments, a closed input and outputs that go nowhere. Sockets and name lookup are absent,
/// so a backend that imports them does not start.
const WASI: [&str; 20] = [
    "wasi:cli/environment",
    "wasi:cli/exit",
    "wasi:cli/stderr",
    "wasi:cli/stdin",
    "wasi:cli/stdout",
    "wasi:cli/terminal-input",
    "wasi:cli/terminal-output",
    "wasi:cli/terminal-stderr",
    "wasi:cli/terminal-stdin",
    "wasi:cli/terminal-stdout",
    "wasi:clocks/monotonic-clock",
    "wasi:clocks/wall-clock",
    "wasi:filesystem/preopens",
    "wasi:filesystem/types",
    "wasi:io/error",
    "wasi:io/poll",
    "wasi:io/streams",
    "wasi:random/insecure",
    "wasi:random/insecure-seed",
    "wasi:random/random",
];

/// Links WASI for a backend with a folder, after checking that it imports nothing else of it.
fn files_imports(
    linker: &mut Linker<GuestState>,
    engine: &Engine,
    component: &Component,
) -> io::Result<()> {
    for (name, _) in component.component_type().imports(engine) {
        let interface = name.split('@').next().unwrap_or(name);
        if interface.starts_with("wasi:") && !WASI.contains(&interface) {
            return Err(io::Error::other(format!(
                "Plugin imports {interface}, which no plugin may use"
            )));
        }
    }
    wasmtime_wasi::p2::add_to_linker_async(linker)
        .map_err(because("Could not link the plugin's files"))
}

type Imports = fn(&mut Linker<GuestState>) -> wasmtime::Result<()>;

/// What a plugin that was granted the workspace's context may import.
fn granted_imports(linker: &mut Linker<GuestState>) -> wasmtime::Result<()> {
    linker
        .root()
        .func_wrap("read-workspace-context", |mut store, (): ()| {
            for_the_guest(store.data_mut(), |state| {
                let context = state.context.take().ok_or_else(|| {
                    wasmtime::Error::msg("Workspace context can be read once per invocation")
                })?;
                Ok((context,))
            })
        })
}

/// The plugin's own store. Its calls are the guest's own work, counted in its time: nothing
/// here waits, and a guest that spent its time in them could otherwise run far past its limit.
fn store_imports(linker: &mut Linker<GuestState>) -> wasmtime::Result<()> {
    fn view<'a>(
        guest: &'a mut wasmtime::StoreContextMut<'_, GuestState>,
    ) -> wasmtime::Result<&'a mut StoreView> {
        let store = guest.data_mut().store.as_mut();
        store.ok_or_else(|| wasmtime::Error::msg("The plugin's store is not open"))
    }
    let mut store = linker.instance("arrumo:plugin/store@0.2.0")?;
    store.func_wrap("get", |mut guest, (key,): (String,)| {
        Ok((view(&mut guest)?.get(&key),))
    })?;
    store.func_wrap("set", |mut guest, (key, value): (String, Vec<u8>)| {
        Ok((view(&mut guest)?.set(key, value),))
    })?;
    store.func_wrap("delete", |mut guest, (key,): (String,)| {
        view(&mut guest)?.delete(&key);
        Ok(())
    })?;
    store.func_wrap("keys", |mut guest, (prefix,): (String,)| {
        Ok((view(&mut guest)?.keys(&prefix),))
    })
}

/// Runs one call on a thread of its own and waits for it. The call blocks its thread on a
/// runtime, which a caller on an async thread could not do, so whoever calls no longer matters.
fn execute_component(
    binary: &[u8],
    input: &str,
    mut granted: Granted,
    limits: &Limits,
    imports: Imports,
    wanted: &mut dyn FnMut() -> bool,
) -> Result<Answer, Stopped> {
    if binary.len() as u64 > MAX_COMPONENT_BYTES || input.len() > MAX_PLUGIN_IO_BYTES {
        return Err(io::Error::other("Plugin component or input exceeds the size limit").into());
    }
    let files = granted.files.take();
    let unwanted = Arc::new(AtomicBool::new(false));
    let (ending, ended) = mpsc::channel::<()>();
    thread::scope(|scope| {
        let theirs = unwanted.clone();
        let call = thread::Builder::new()
            .name("arrumo-plugin-call".into())
            .spawn_scoped(scope, || {
                // Dropped when this thread ends, however it ends, which is what the asker
                // waits for.
                let _ending = ending;
                if let Some(files) = &files
                    && let Some(over) = files.prepare()?
                {
                    return Err(over.into());
                }
                // The call's own runtime: dropping it waits for whatever the call left
                // running on other threads, so nothing of the call outlives this function.
                let waits = tokio::runtime::Builder::new_current_thread()
                    .enable_time()
                    .build()
                    .map_err(because("Could not start the plugin's runtime"))?;
                let files = files.as_ref();
                let mut ended = waits.block_on(call_component(
                    binary, input, granted, files, limits, imports, theirs,
                ));
                // Emptied only now that no file operation of the call is still running.
                drop(waits);
                if let (Some(files), Err(stopped)) = (files, &mut ended)
                    && stopped.overfilled
                    && let Err(error) = files.empty()
                {
                    stopped.error = error;
                }
                ended
            })
            .map_err(because("Could not start the plugin's thread"))?;
        // The asker keeps its own thread, and with it whatever it reads to answer `wanted`.
        // Once the call is unwanted it stops itself, at its next look or its next deadline.
        while let Err(mpsc::RecvTimeoutError::Timeout) = ended.recv_timeout(ASK_EVERY) {
            if !unwanted.load(Ordering::Relaxed) && !wanted() {
                unwanted.store(true, Ordering::Relaxed);
            }
        }
        call.join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

async fn call_component(
    binary: &[u8],
    input: &str,
    granted: Granted,
    files: Option<&Scratch>,
    limits: &Limits,
    imports: Imports,
    unwanted: Arc<AtomicBool>,
) -> Result<Answer, Stopped> {
    let Runtime { engine, clock } = runtime()?;
    let component = Component::from_binary(engine, binary)
        .map_err(because("Invalid plugin WebAssembly component"))?;
    let store_limits = StoreLimitsBuilder::new()
        .memory_size(limits.memory_bytes)
        .table_elements(4096)
        .instances(16)
        .memories(1)
        .tables(4)
        .build();
    let (with_context, with_store) = (granted.context.is_some(), granted.store.is_some());
    let time = GuestTime::of(limits.time, unwanted);
    let mut wasi = WasiCtxBuilder::new();
    // What the guest may make the app hold for it in one call of an import.
    wasi.max_random_size(MAX_PLUGIN_IO_BYTES as u64);
    if let Some(files) = files {
        wasi.preopened_dir(&files.folder, ".", FsPerms::ReadWrite)
            .map_err(because("Could not open the plugin's folder"))?;
    }
    let mut open = ResourceTable::new();
    open.set_max_capacity(MAX_OPEN);
    let mut store = Store::new(
        engine,
        GuestState {
            limits: store_limits,
            context: granted.context,
            store: granted.store,
            time: time.clone(),
            wasi: wasi.build(),
            open,
        },
    );
    store.limiter(|state| &mut state.limits);
    store
        .set_fuel(limits.fuel)
        .map_err(because("Could not enforce plugin execution budget"))?;
    // A store's deadline has passed until one is set, so the guest could not start without this.
    // A deadline comes at every look, and the guest goes on from it only while it is wanted and
    // has time left: time it waited for the app is not counted, and a deadline that came late
    // ends it.
    let _running = clock.run();
    store.set_epoch_deadline(Clock::ticks(limits.time.min(LOOK_EVERY)));
    store.epoch_deadline_callback(|store| {
        let time = &store.data().time;
        let left = time.left();
        Ok(if left.is_zero() || time.unwanted() {
            UpdateDeadline::Interrupt
        } else {
            UpdateDeadline::Continue(Clock::ticks(left.min(LOOK_EVERY)))
        })
    });
    let mut linker = Linker::<GuestState>::new(engine);
    if with_context {
        imports(&mut linker).map_err(because("Could not link the granted plugin API"))?;
    }
    if with_store {
        store_imports(&mut linker).map_err(because("Could not link the plugin's store"))?;
    }
    if files.is_some() {
        files_imports(&mut linker, engine, &component)?;
    }
    let call = async {
        let instance = linker
            .instantiate_async(&mut store, &component)
            .await
            .map_err(because("Plugin could not start in the isolated runtime"))?;
        let invoke = instance
            .get_typed_func::<(&str,), (String,)>(&mut store, "invoke")
            .map_err(because(
                "Plugin does not implement the backend invocation contract",
            ))?;
        let answered = invoke.call_async(&mut store, (input,)).await;
        answered.map_err(|error| {
            const BUDGET: &str = "Plugin execution failed or exceeded its resource budget";
            let (outcome, message) = match error.downcast_ref::<Trap>() {
                // Interrupted with time left, so not by its limit: it was no longer wanted.
                Some(Trap::Interrupt) if !time.left().is_zero() => (
                    CallOutcome::Unwanted,
                    "The plugin call was stopped before it finished",
                ),
                Some(Trap::Interrupt) => (
                    CallOutcome::OutOfTime,
                    "Plugin ran longer than its time limit",
                ),
                Some(Trap::OutOfFuel) => (CallOutcome::OutOfWork, BUDGET),
                _ => (CallOutcome::Failed, BUDGET),
            };
            Stopped {
                outcome,
                error: because(message)(error),
                overfilled: false,
            }
        })
    };
    let (output,) = within(&time, files, call).await?;
    // Once more, for what the guest wrote since the last look. Its answer, and what it changed
    // in its store, count only if its folder is within its size.
    if let Some(files) = files
        && let Some(over) = files.over()?
    {
        return Err(over.into());
    }
    if output.len() > MAX_PLUGIN_IO_BYTES {
        return Err(io::Error::other("Plugin output exceeds the size limit").into());
    }
    let value =
        serde_json::from_str(&output).map_err(because("Plugin output is not valid JSON"))?;
    Ok(Answer {
        value,
        bytes: output.len(),
        store: store.into_data().store,
    })
}

struct Runtime {
    engine: Engine,
    clock: &'static Clock,
}

fn runtime() -> io::Result<&'static Runtime> {
    static RUNTIME: OnceLock<Result<Runtime, String>> = OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            let mut config = Config::new();
            config.consume_fuel(true);
            config.epoch_interruption(true);
            config.max_wasm_stack(512 * 1024);
            let engine = Engine::new(&config).map_err(|error| format!("{error:#}"))?;
            let clock = Clock::start(engine.clone()).map_err(|error| error.to_string())?;
            Ok(Runtime { engine, clock })
        })
        .as_ref()
        .map_err(|cause| because("Could not initialize plugin runtime")(cause.clone()))
}

/// Turns the engine's epochs into time: its thread advances the epoch every [`Clock::TICK`]
/// while a plugin runs, and sleeps while none does.
struct Clock {
    running: Mutex<usize>,
    started: Condvar,
}

impl Clock {
    const TICK: Duration = Duration::from_millis(50);

    fn start(engine: Engine) -> io::Result<&'static Self> {
        static CLOCK: Clock = Clock {
            running: Mutex::new(0),
            started: Condvar::new(),
        };
        thread::Builder::new()
            .name("arrumo-plugin-clock".into())
            .spawn(move || {
                loop {
                    let mut running = CLOCK.count();
                    while *running == 0 {
                        running = CLOCK
                            .started
                            .wait(running)
                            .unwrap_or_else(PoisonError::into_inner);
                    }
                    drop(running);
                    thread::sleep(Self::TICK);
                    engine.increment_epoch();
                }
            })?;
        Ok(&CLOCK)
    }

    fn count(&self) -> std::sync::MutexGuard<'_, usize> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keeps the clock ticking until the returned value is dropped.
    fn run(&'static self) -> Running {
        *self.count() += 1;
        self.started.notify_one();
        Running(self)
    }

    /// The epochs until `time` has passed, if every tick came on time.
    fn ticks(time: Duration) -> u64 {
        time.as_millis().div_ceil(Self::TICK.as_millis()).max(1) as u64
    }
}

struct Running(&'static Clock);

impl Drop for Running {
    fn drop(&mut self) {
        *self.0.count() -= 1;
    }
}

#[cfg(test)]
mod files_tests;
#[cfg(test)]
mod stop_tests;

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) const ECHO: &str = r#"
      (component
        (core module $m
          (memory (export "mem") 2)
          (func (export "alloc") (param i32 i32 i32 i32) (result i32) i32.const 64)
          (func (export "echo") (param $ptr i32) (param $len i32) (result i32)
            (i32.store (i32.const 0) (local.get $ptr))
            (i32.store (i32.const 4) (local.get $len))
            i32.const 0))
        (core instance $i (instantiate $m))
        (alias core export $i "mem" (core memory $mem))
        (alias core export $i "alloc" (core func $alloc))
        (func (export "invoke") (param "input" string) (result string)
          (canon lift (core func $i "echo") (memory $mem) (realloc $alloc))))
    "#;

    const READ_CONTEXT: &str = r#"
      (component
        (import "read-workspace-context" (func $read (result string)))
        (core module $memory
          (memory (export "mem") 2)
          (func (export "alloc") (param i32 i32 i32 i32) (result i32) i32.const 64))
        (core instance $shared (instantiate $memory))
        (alias core export $shared "mem" (core memory $mem))
        (alias core export $shared "alloc" (core func $alloc))
        (core func $lower (canon lower (func $read) (memory $mem) (realloc $alloc)))
        (core module $reader
          (import "host" "read" (func $read (param i32)))
          (func (export "invoke") (param i32 i32) (result i32)
            i32.const 0 call $read i32.const 0))
        (core instance $imports (export "read" (func $lower)))
        (core instance $guest (instantiate $reader (with "host" (instance $imports))))
        (func (export "invoke") (param "input" string) (result string)
          (canon lift (core func $guest "invoke") (memory $mem) (realloc $alloc))))
    "#;

    #[test]
    fn reads_only_the_granted_workspace_and_revokes_after_package_change() {
        use std::io::Write;

        let store = WorkspaceStore::open(":memory:").unwrap();
        let allowed = store.create("Allowed").unwrap().id;
        let other = store.create("Other").unwrap().id;
        store.set_workspace_context(allowed, "Shared").unwrap();
        store.set_workspace_context(other, "Private").unwrap();
        let mut package = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        package.start_file("manifest.json", options).unwrap();
        package.write_all(br#"{
            "schemaVersion": 4, "id": "fixture-reader", "name": "Fixture", "description": "Fixture",
            "capabilities": {"reader": {"name": "Read context", "description": "Fixture"}},
            "code": {"backend": {"component": "reader.wasm", "permissions": ["workspace-context-read"]}}
        }"#).unwrap();
        package.start_file("reader.wasm", options).unwrap();
        package
            .write_all(&wat::parse_str(READ_CONTEXT).unwrap())
            .unwrap();
        let bytes = package.finish().unwrap().into_inner();
        store.install_plugin_zip_on(bytes.as_slice());
        let input = Value::Null;
        let invoke =
            |workspace| store.invoke_plugin_in_workspace("fixture-reader", workspace, &input);
        let reviewed = store
            .plugin_context_requests(allowed)
            .unwrap()
            .into_iter()
            .find(|request| request.plugin_id == "fixture-reader")
            .unwrap();
        assert!(!reviewed.granted);
        assert!(
            store
                .apply_reviewed_plugin_context_grant("fixture-reader", allowed, "stale", true)
                .is_err()
        );
        store
            .apply_reviewed_plugin_context_grant(
                "fixture-reader",
                allowed,
                &reviewed.package_sha256,
                true,
            )
            .unwrap();
        assert_eq!(invoke(allowed).unwrap(), "Shared");
        store
            .apply_reviewed_plugin_context_grant(
                "fixture-reader",
                allowed,
                &reviewed.package_sha256,
                false,
            )
            .unwrap();
        assert!(invoke(allowed).is_err());
        assert!(
            store
                .set_plugin_context_grant("fixture-reader", 999, true)
                .is_err()
        );
        store
            .set_plugin_context_grant("fixture-reader", allowed, true)
            .unwrap();
        assert_eq!(invoke(allowed).unwrap(), "Shared");
        assert!(invoke(other).is_err());
        assert!(
            store
                .invoke_plugin_component("fixture-reader", &input)
                .is_err()
        );
        store
            .set_plugin_context_grant("fixture-reader", allowed, false)
            .unwrap();
        assert!(invoke(allowed).is_err());
        store
            .set_plugin_context_grant("fixture-reader", allowed, true)
            .unwrap();
        store.0.execute(
            "UPDATE installed_plugin_manifests SET package_sha256 = ?1 WHERE plugin_id = 'fixture-reader'",
            ["0".repeat(64)],
        ).unwrap();
        assert!(
            !store
                .plugin_context_granted("fixture-reader", allowed)
                .unwrap()
        );
        assert!(invoke(allowed).is_err());
    }

    #[test]
    fn executes_component_with_bounded_json() {
        let binary = wat::parse_str(ECHO).unwrap();
        assert_eq!(
            execute_component(
                &binary,
                r#"{"hello":"world"}"#,
                Granted::default(),
                &LIMITS,
                granted_imports,
                &mut || true
            )
            .unwrap()
            .value,
            serde_json::json!({"hello": "world"})
        );
        assert!(
            execute_component(
                &binary,
                &"0".repeat(MAX_PLUGIN_IO_BYTES + 1),
                Granted::default(),
                &LIMITS,
                granted_imports,
                &mut || true
            )
            .is_err()
        );
        assert!(
            execute_component(
                &binary,
                "invalid",
                Granted::default(),
                &LIMITS,
                granted_imports,
                &mut || true
            )
            .is_err()
        );
    }

    #[test]
    fn invokes_only_the_registered_zip_entrypoint() {
        use std::io::Write;

        let store = WorkspaceStore::open(":memory:").unwrap();
        let mut package = zip::ZipWriter::new(Cursor::new(Vec::new()));
        package
            .start_file("manifest.json", zip::write::SimpleFileOptions::default())
            .unwrap();
        package.write_all(br#"{
            "schemaVersion": 3, "id": "fixture-runtime", "name": "Fixture", "description": "Fixture",
            "capabilities": {"echo": {"name": "Echo", "description": "Fixture"}},
            "code": {"backend": {"component": "backend/echo.wasm"}}
        }"#).unwrap();
        package
            .start_file(
                "backend/echo.wasm",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
        package.write_all(&wat::parse_str(ECHO).unwrap()).unwrap();
        let bytes = package.finish().unwrap().into_inner();
        let input = serde_json::json!({"items": [1, 2, 3]});
        assert!(
            store
                .invoke_plugin_component("fixture-runtime", &input)
                .is_err()
        );
        store.install_plugin_zip_on(bytes.as_slice());
        assert_eq!(
            store
                .invoke_plugin_component("fixture-runtime", &input)
                .unwrap(),
            input
        );
        store
            .remove_installed_plugin_manifest("fixture-runtime")
            .unwrap();
        assert!(
            store
                .invoke_plugin_component("fixture-runtime", &input)
                .is_err()
        );
    }

    #[test]
    fn denies_host_imports_and_stops_infinite_work() {
        let imports = ECHO.replace("(component", "(component (import \"host-read\" (func))");
        let binary = wat::parse_str(imports).unwrap();
        assert!(
            execute_component(
                &binary,
                "null",
                Granted::default(),
                &LIMITS,
                granted_imports,
                &mut || true
            )
            .unwrap_err()
            .to_string()
            .contains("isolated runtime")
        );
        let looping = ECHO.replace("i32.const 0))", "(loop $spin (br $spin)) i32.const 0))");
        let binary = wat::parse_str(looping).unwrap();
        let stopped = execute_component(
            &binary,
            "null",
            Granted::default(),
            &LIMITS,
            granted_imports,
            &mut || true,
        )
        .unwrap_err();
        assert_eq!(stopped.outcome, CallOutcome::OutOfWork);
        assert!(stopped.to_string().contains("resource budget"));
    }

    const LOOPING: (&str, &str) = ("i32.const 0))", "(loop $spin (br $spin)) i32.const 0))");

    /// Fuel that never runs out, so only the clock can stop the guest.
    fn timed(time: Duration) -> Limits {
        Limits {
            fuel: u64::MAX,
            time,
            ..LIMITS
        }
    }

    fn stopped_after(binary: &[u8], time: Duration) -> Duration {
        let started = std::time::Instant::now();
        let error = execute_component(
            binary,
            "null",
            Granted::default(),
            &timed(time),
            granted_imports,
            &mut || true,
        )
        .unwrap_err();
        assert_eq!(error.outcome, CallOutcome::OutOfTime);
        assert!(error.to_string().contains("time limit"), "{error}");
        started.elapsed()
    }

    #[test]
    fn stops_work_that_outlasts_its_time() {
        let binary = wat::parse_str(ECHO.replace(LOOPING.0, LOOPING.1)).unwrap();
        let limit = Duration::from_millis(200);
        let took = stopped_after(&binary, limit);
        assert!(took >= limit, "stopped after {took:?}");
        assert!(took < Duration::from_secs(4), "stopped after {took:?}");
        // The guest is free to start again afterwards.
        let echo = wat::parse_str(ECHO).unwrap();
        assert_eq!(
            execute_component(
                &echo,
                "1",
                Granted::default(),
                &LIMITS,
                granted_imports,
                &mut || true
            )
            .unwrap()
            .value,
            serde_json::json!(1)
        );
    }

    #[test]
    fn a_short_call_does_not_end_a_longer_one_early() {
        let binary = wat::parse_str(ECHO.replace(LOOPING.0, LOOPING.1)).unwrap();
        let long = Duration::from_millis(900);
        thread::scope(|scope| {
            let longer = scope.spawn(|| stopped_after(&binary, long));
            for _ in 0..4 {
                stopped_after(&binary, Duration::from_millis(100));
            }
            let took = longer.join().unwrap();
            assert!(took >= long, "stopped after {took:?}");
        });
    }

    #[test]
    fn refuses_memory_beyond_the_limit() {
        // The guest stops itself unless the growth was refused.
        let growing = |pages: u32| {
            let guest = ECHO.replace(
                "(i32.store (i32.const 0) (local.get $ptr))",
                &format!(
                    "(if (i32.ne (memory.grow (i32.const {pages})) (i32.const -1)) (then unreachable))
                     (i32.store (i32.const 0) (local.get $ptr))"
                ),
            );
            execute_component(
                &wat::parse_str(guest).unwrap(),
                "1",
                Granted::default(),
                &LIMITS,
                granted_imports,
                &mut || true,
            )
            .map(|answer| answer.value)
        };
        let page = 64 * 1024;
        assert_eq!(growing((LIMITS.memory_bytes / page) as u32).unwrap(), 1);
        assert!(growing(1).is_err());
    }

    #[test]
    fn a_declared_sandbox_is_bounded_by_its_memory_and_time_and_not_by_work() {
        let declared = |sandbox: Value| {
            Limits::declared(&serde_json::from_value::<PluginSandbox>(sandbox).unwrap())
        };
        // What is not declared stays as every other plugin has it.
        let unsaid = declared(serde_json::json!({}));
        assert_eq!(
            (unsaid.memory_bytes, unsaid.time),
            (LIMITS.memory_bytes, LIMITS.time)
        );

        // Work that the budget of the others ends at once runs until the declared time.
        let looping = wat::parse_str(ECHO.replace(LOOPING.0, LOOPING.1)).unwrap();
        let a_second = declared(serde_json::json!({"limits": {"seconds": 1}}));
        let started = Instant::now();
        let stopped = execute_component(
            &looping,
            "null",
            Granted::default(),
            &a_second,
            granted_imports,
            &mut || true,
        )
        .unwrap_err();
        assert_eq!(stopped.outcome, CallOutcome::OutOfTime);
        assert!(started.elapsed() >= Duration::from_secs(1));

        // The guest stops itself unless the growth was refused: 300 pages are more than the
        // 16 MiB of the others and less than the 32 declared.
        let grows = ECHO.replace(
            "(i32.store (i32.const 0) (local.get $ptr))",
            "(if (i32.ne (memory.grow (i32.const 300)) (i32.const -1)) (then unreachable))
             (i32.store (i32.const 0) (local.get $ptr))",
        );
        let grows = wat::parse_str(grows).unwrap();
        let refused = |limits: &Limits| {
            execute_component(
                &grows,
                "1",
                Granted::default(),
                limits,
                granted_imports,
                &mut || true,
            )
            .is_ok()
        };
        assert!(refused(&LIMITS));
        assert!(!refused(&declared(
            serde_json::json!({"limits": {"memoryMiB": 32}})
        )));
    }

    /// Stands in for an import that takes the app a while, such as a request.
    fn slow_import(linker: &mut Linker<GuestState>) -> wasmtime::Result<()> {
        linker
            .root()
            .func_wrap("read-workspace-context", |mut store, (): ()| {
                for_the_guest(store.data_mut(), |_| {
                    thread::sleep(WAIT);
                    Ok((String::from("1"),))
                })
            })
    }

    fn quick_import(linker: &mut Linker<GuestState>) -> wasmtime::Result<()> {
        linker
            .root()
            .func_wrap("read-workspace-context", |mut store, (): ()| {
                for_the_guest(store.data_mut(), |_| Ok((String::from("1"),)))
            })
    }

    const WAIT: Duration = Duration::from_millis(500);
    const READS: &str = "i32.const 0 call $read i32.const 0))";

    fn reading(
        guest: &str,
        limit: Duration,
        imports: Imports,
    ) -> (Result<Value, Stopped>, Duration) {
        let binary = wat::parse_str(READ_CONTEXT.replace(READS, guest)).unwrap();
        let started = Instant::now();
        let granted = Granted {
            context: Some(String::new()),
            ..Granted::default()
        };
        let result = execute_component(
            &binary,
            "null",
            granted,
            &timed(limit),
            imports,
            &mut || true,
        );
        (result.map(|answer| answer.value), started.elapsed())
    }

    /// A wait inside an import is no code of the guest's, so the engine's deadline cannot end
    /// it. No shipped import waits yet; the call that stands in for one here never ends.
    #[test]
    fn a_call_that_waits_is_dropped_when_its_time_is_used_up() {
        let waits = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let never = || async {
            std::future::pending::<()>().await;
            Ok(())
        };
        let limit = Duration::from_millis(200);
        let time = GuestTime::of(limit, Arc::default());
        let stopped = waits.block_on(within(&time, None, never())).unwrap_err();
        assert_eq!(stopped.outcome, CallOutcome::OutOfTime);
        let took = time.started.elapsed();
        assert!(limit <= took && took < limit * 5, "dropped after {took:?}");

        // Time the guest waited for the app is given back, once.
        let time = GuestTime::of(limit, Arc::default());
        time.waited(WAIT);
        let stopped = waits.block_on(within(&time, None, never())).unwrap_err();
        assert_eq!(stopped.outcome, CallOutcome::OutOfTime);
        let took = time.started.elapsed();
        assert!(took >= limit + WAIT, "dropped after {took:?}");

        // A call that ends in time gives its answer.
        let quick = async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            Ok(7)
        };
        assert_eq!(
            waits
                .block_on(within(&GuestTime::of(limit, Arc::default()), None, quick))
                .unwrap(),
            7
        );
    }

    /// The app calls plugins from blocking threads and from threads of its own. A call must also
    /// answer from an async thread, where blocking in place would panic.
    #[test]
    fn a_call_answers_whatever_thread_asks() {
        fn echo() -> Value {
            let binary = wat::parse_str(ECHO).unwrap();
            execute_component(
                &binary,
                "[1]",
                Granted::default(),
                &LIMITS,
                granted_imports,
                &mut || true,
            )
            .unwrap()
            .value
        }
        let expected = serde_json::json!([1]);
        assert_eq!(thread::spawn(echo).join().unwrap(), expected);
        let app = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .build()
            .unwrap();
        assert_eq!(app.block_on(app.spawn_blocking(echo)).unwrap(), expected);
        assert_eq!(app.block_on(app.spawn(async { echo() })).unwrap(), expected);
        // On the thread that drives a runtime, too.
        assert_eq!(app.block_on(async { echo() }), expected);
    }

    #[test]
    fn waiting_for_the_app_does_not_use_the_guests_time() {
        let limit = Duration::from_millis(200);
        assert!(WAIT > limit);
        let (answer, took) = reading(READS, limit, slow_import);
        assert_eq!(answer.unwrap(), 1);
        assert!(took >= WAIT, "answered after {took:?}");
    }

    #[test]
    fn a_wait_does_not_give_the_guest_its_time_again() {
        let limit = Duration::from_millis(200);
        let then_loops = "i32.const 0 call $read (loop $spin (br $spin)) i32.const 0))";
        let (answer, took) = reading(then_loops, limit, slow_import);
        assert!(answer.unwrap_err().to_string().contains("time limit"));
        assert!(took >= WAIT + limit, "stopped after {took:?}");
        assert!(
            took < WAIT + Duration::from_secs(4),
            "stopped after {took:?}"
        );
    }

    #[test]
    fn calls_to_the_app_do_not_outrun_the_limit() {
        let limit = Duration::from_millis(200);
        let keeps_calling = "(loop $again i32.const 0 call $read (br $again)) i32.const 0))";
        let (answer, took) = reading(keeps_calling, limit, quick_import);
        assert!(answer.unwrap_err().to_string().contains("time limit"));
        assert!(took >= limit, "stopped after {took:?}");
        assert!(took < Duration::from_secs(4), "stopped after {took:?}");
    }
}
