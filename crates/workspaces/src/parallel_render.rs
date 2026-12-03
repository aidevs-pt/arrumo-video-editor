//! Renders the parts of a video side by side, as many at once as the render memory level allows.
//! Parts run on worker threads that only start FFmpeg; the calling thread keeps the run's lease,
//! since the store cannot be shared between threads, and stops every part when it is lost or one
//! part fails.

use std::{
    error::Error,
    io,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

/// Checks whether rendering should go on, as FFmpeg runs.
pub(crate) type Check<'a> = &'a mut dyn FnMut() -> Result<(), Box<dyn Error>>;

/// Renders one part, given its index and its check.
pub(crate) type RenderPart<'a, T> =
    dyn Fn(usize, Check<'_>) -> Result<T, Box<dyn Error>> + Sync + 'a;

/// Renders parts `0..count` with `render`, giving each a check that fails once rendering must
/// stop, and returns their results in order. `keep` keeps the run going and is called from this
/// thread only.
pub(crate) fn render_parts<T: Send>(
    count: usize,
    render: &RenderPart<'_, T>,
    keep: Check<'_>,
) -> Result<Vec<T>, Box<dyn Error>> {
    render_parts_on(crate::render_memory::budget().parallel, count, render, keep)
}

fn render_parts_on<T: Send>(
    workers: usize,
    count: usize,
    render: &RenderPart<'_, T>,
    keep: Check<'_>,
) -> Result<Vec<T>, Box<dyn Error>> {
    let workers = workers.min(count);
    if workers <= 1 {
        return (0..count).map(|index| render(index, &mut *keep)).collect();
    }
    let next = AtomicUsize::new(0);
    let stop = AtomicBool::new(false);
    let (sender, receiver) = mpsc::channel();
    let mut results: Vec<Option<T>> = (0..count).map(|_| None).collect();
    let mut failure: Option<Box<dyn Error>> = None;
    thread::scope(|scope| {
        for _ in 0..workers {
            let sender = sender.clone();
            let (next, stop) = (&next, &stop);
            scope.spawn(move || {
                let mut check = || -> Result<(), Box<dyn Error>> {
                    if stop.load(Ordering::Relaxed) {
                        Err(Box::new(Stopped))
                    } else {
                        Ok(())
                    }
                };
                while !stop.load(Ordering::Relaxed) {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    if index >= count {
                        break;
                    }
                    let result = render(index, &mut check).map_err(sendable);
                    if result.is_err() {
                        stop.store(true, Ordering::Relaxed);
                    }
                    if sender.send((index, result)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(sender);
        loop {
            match receiver.recv_timeout(Duration::from_millis(250)) {
                Ok((index, Ok(value))) => results[index] = Some(value),
                Ok((_, Err(error))) => {
                    stop.store(true, Ordering::Relaxed);
                    if failure.is_none() && !error.is::<Stopped>() {
                        failure = Some(error);
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
            if failure.is_none()
                && let Err(error) = keep()
            {
                stop.store(true, Ordering::Relaxed);
                failure = Some(error);
            }
        }
    });
    if let Some(failure) = failure {
        return Err(failure);
    }
    results
        .into_iter()
        .map(|result| result.ok_or_else(|| Box::new(Stopped) as Box<dyn Error>))
        .collect()
}

/// A part stopped because another failed or the run was lost; the other failure is reported.
#[derive(Debug)]
struct Stopped;

impl std::fmt::Display for Stopped {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Rendering stopped")
    }
}

impl Error for Stopped {}

/// A part's failure, made to cross back to the calling thread. Running out of memory stays
/// [`OutOfMemory`](crate::render_memory::OutOfMemory) so the app can say so, and I/O errors keep
/// their kind.
fn sendable(error: Box<dyn Error>) -> Box<dyn Error + Send + Sync> {
    if error.is::<Stopped>() {
        return Box::new(Stopped);
    }
    if crate::render_memory::is_out_of_memory(&*error) {
        let cause = io::Error::other(crate::reported::copied(error));
        return Box::new(crate::render_memory::OutOfMemory(cause));
    }
    match error.downcast::<io::Error>() {
        Ok(error) => error,
        Err(error) => crate::reported::copied(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::time::Instant;

    #[test]
    fn parts_render_at_once_and_come_back_in_order() {
        let running = AtomicUsize::new(0);
        let most = AtomicUsize::new(0);
        let started = Instant::now();
        let results = {
            render_parts_on(
                3,
                7,
                &|index, check| {
                    let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                    most.fetch_max(now, Ordering::SeqCst);
                    thread::sleep(Duration::from_millis(100));
                    check()?;
                    running.fetch_sub(1, Ordering::SeqCst);
                    Ok(index * 10)
                },
                &mut || Ok(()),
            )
            .unwrap()
        };
        assert_eq!(results, [0, 10, 20, 30, 40, 50, 60]);
        assert_eq!(most.load(Ordering::SeqCst), 3);
        // One at a time would take at least 700 ms; a busy runner stretches the rest.
        assert!(
            started.elapsed() < Duration::from_millis(700),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn one_part_failing_stops_the_rest_and_keeps_its_cause() {
        let rendered = Mutex::new(Vec::new());
        let error = {
            render_parts_on(
                3,
                20,
                &|index, check| {
                    if index == 1 {
                        let failure = io::Error::new(io::ErrorKind::PermissionDenied, "locked");
                        return Err(crate::render_memory::OutOfMemory(failure).into());
                    }
                    for _ in 0..10 {
                        thread::sleep(Duration::from_millis(20));
                        check()?;
                    }
                    rendered.lock().unwrap().push(index);
                    Ok(())
                },
                &mut || Ok(()),
            )
            .unwrap_err()
        };
        assert!(crate::render_memory::is_out_of_memory(&*error), "{error}");
        assert!(rendered.lock().unwrap().len() < 5, "the rest stopped");
    }

    #[test]
    fn a_lost_run_stops_every_part() {
        let mut calls = 0;
        let error = {
            render_parts_on::<()>(
                3,
                3,
                &|_, check| loop {
                    thread::sleep(Duration::from_millis(20));
                    check()?;
                },
                &mut || {
                    calls += 1;
                    if calls > 2 {
                        Err("The run was cancelled".into())
                    } else {
                        Ok(())
                    }
                },
            )
            .unwrap_err()
        };
        assert_eq!(error.to_string(), "The run was cancelled");
    }

    #[test]
    fn lower_levels_render_one_part_at_a_time() {
        let running = AtomicUsize::new(0);
        let most = AtomicUsize::new(0);
        render_parts_on(
            1,
            3,
            &|_, _| {
                most.fetch_max(running.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                running.fetch_sub(1, Ordering::SeqCst);
                Ok(())
            },
            &mut || Ok(()),
        )
        .unwrap();
        assert_eq!(most.load(Ordering::SeqCst), 1);
    }
}
