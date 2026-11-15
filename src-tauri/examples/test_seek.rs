use rodio::{Decoder, Source};
use std::fs::File;
use std::io::BufReader;

fn main() {
    let path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "test_music.mp3".to_string());
    let file = File::open(&path).unwrap();
    let reader = BufReader::new(file);
    let mut decoder = Decoder::new(reader).unwrap();

    println!("Total duration: {:?}", decoder.total_duration());

    match decoder.try_seek(std::time::Duration::from_secs(10)) {
        Ok(_) => println!("try_seek 10s: Ok"),
        Err(e) => println!("try_seek 10s Error: {:?}", e),
    }
}
