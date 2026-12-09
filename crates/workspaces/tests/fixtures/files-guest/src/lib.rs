//! Does what its input says with ordinary file calls and answers what happened, as JSON text.
//! Input: a JSON string, `"<what> <arguments>"`.

wit_bindgen::generate!({
    inline: "
        package arrumo:plugin@0.2.0;
        world plugin {
            export invoke: func(input: string) -> string;
        }
    ",
});

use std::{fs, io::Write, thread, time::Duration};

struct Plugin;

fn told<T: std::fmt::Debug>(result: std::io::Result<T>) -> String {
    match result {
        Ok(value) => format!("ok {value:?}"),
        Err(error) => format!("refused {:?}", error.kind()),
    }
}

fn megabytes(file: &mut fs::File, count: u64) -> std::io::Result<()> {
    let megabyte = vec![7u8; 1 << 20];
    (0..count).try_for_each(|_| file.write_all(&megabyte))
}

fn act(what: &str, on: &str) -> String {
    let pair = || on.split_once(' ').unwrap_or((on, ""));
    match what {
        "write" => told(fs::write(pair().0, pair().1)),
        "read" => told(fs::read_to_string(on)),
        "list" => told(fs::read_dir(on).map(|entries| entries.count())),
        "folder" => told(fs::create_dir_all(on)),
        "rename" => told(fs::rename(pair().0, pair().1)),
        "hard-link" => told(fs::hard_link(pair().0, pair().1)),
        // Makes a link, then reads through it.
        "link" => {
            #[allow(deprecated)]
            let made = fs::soft_link(pair().0, pair().1);
            format!("{} then {}", told(made), told(fs::read_to_string(pair().1)))
        }
        // Writes so many megabytes and answers at once.
        "fill" => told(
            fs::File::create("fill.bin")
                .and_then(|mut file| megabytes(&mut file, on.parse().unwrap())),
        ),
        // Writes them and stays, so it is the look at the folder that ends the call.
        "fill-and-stay" => {
            let filled = fs::File::create("fill.bin")
                .and_then(|mut file| megabytes(&mut file, on.parse().unwrap()));
            thread::sleep(Duration::from_secs(60));
            told(filled)
        }
        "many" => told(
            (0..on.parse().unwrap())
                .try_for_each(|index: u32| fs::write(format!("file-{index}"), "")),
        ),
        // Holds so many files open at once.
        "open" => {
            let held: Vec<_> = (0..on.parse().unwrap())
                .map_while(|index: u32| fs::File::create(format!("held-{index}")).ok())
                .collect();
            format!("held {}", held.len())
        }
        // Holds so many files open and writes to and reads from each while all are open.
        "use" => {
            use std::io::{Read, Seek};
            let open = |index: u32| {
                let name = format!("used-{index}");
                fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .open(name)
            };
            let mut held: Vec<_> = (0..on.parse().unwrap())
                .map_while(|index| open(index).ok())
                .collect();
            let mut used = 0;
            for file in &mut held {
                let mut read = String::new();
                let done = file
                    .write_all(b"used")
                    .and_then(|()| file.rewind())
                    .and_then(|()| file.read_to_string(&mut read));
                used += usize::from(done.is_ok() && read == "used");
            }
            format!("held {}, used {used}", held.len())
        }
        // Writes to both of its outputs, which lead nowhere.
        "say" => {
            println!("{on}");
            eprintln!("{on}");
            "said".into()
        }
        "sleep" => {
            thread::sleep(Duration::from_secs(on.parse().unwrap()));
            "slept".into()
        }
        // Computes without end, and never asks the app for anything.
        "spin" => loop {
            std::hint::black_box(0);
        },
        // Writes, reads and removes one file without end.
        "churn" => loop {
            let _ = fs::write("churn.bin", [7u8; 1024]);
            let _ = fs::read("churn.bin");
            let _ = fs::remove_file("churn.bin");
        },
        // Leaves a new file every moment, without end.
        "litter" => (0u32..)
            .map(|index| {
                let _ = fs::write(format!("litter-{index}"), "");
                thread::sleep(Duration::from_millis(20));
            })
            .last()
            .map_or("ended".into(), |()| "ended".into()),
        "given" => format!(
            "{} variables, {} arguments",
            std::env::vars().count(),
            std::env::args().count()
        ),
        #[cfg(feature = "net")]
        "connect" => told(std::net::TcpStream::connect(on).map(|_| ())),
        _ => "unknown".into(),
    }
}

impl Guest for Plugin {
    fn invoke(input: String) -> String {
        // An action's input comes wrapped: {"action": "…", "input": "<what> <arguments>"}.
        let input = input
            .split_once("\"input\":")
            .map_or(input.as_str(), |(_, wrapped)| wrapped.trim_end_matches('}'));
        let input: String = input.trim_matches('"').replace("\\\\", "\\");
        let (what, on) = input.split_once(' ').unwrap_or((&input, ""));
        format!("{:?}", act(what, on))
    }
}

export!(Plugin);
