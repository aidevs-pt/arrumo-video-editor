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
        "fill" => told(fs::File::create("fill.bin").and_then(|mut file| megabytes(&mut file, on.parse().unwrap()))),
        // Writes them and stays, so it is the look at the folder that ends the call.
        "fill-and-stay" => {
            let filled = fs::File::create("fill.bin").and_then(|mut file| megabytes(&mut file, on.parse().unwrap()));
            thread::sleep(Duration::from_secs(60));
            told(filled)
        }
        "many" => told((0..on.parse().unwrap()).try_for_each(|index: u32| fs::write(format!("file-{index}"), ""))),
        // Holds so many files open at once.
        "open" => {
            let held: Vec<_> = (0..on.parse().unwrap())
                .map_while(|index: u32| fs::File::create(format!("held-{index}")).ok())
                .collect();
            format!("held {}", held.len())
        }
        "sleep" => {
            thread::sleep(Duration::from_secs(on.parse().unwrap()));
            "slept".into()
        }
        "given" => format!("{} variables, {} arguments", std::env::vars().count(), std::env::args().count()),
        #[cfg(feature = "net")]
        "connect" => told(std::net::TcpStream::connect(on).map(|_| ())),
        _ => "unknown".into(),
    }
}

impl Guest for Plugin {
    fn invoke(input: String) -> String {
        let input: String = input.trim_matches('"').replace("\\\\", "\\");
        let (what, on) = input.split_once(' ').unwrap_or((&input, ""));
        format!("{:?}", act(what, on))
    }
}

export!(Plugin);
