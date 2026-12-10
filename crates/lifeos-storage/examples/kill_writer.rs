use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

use lifeos_contracts::{Batch, Coverage, PROTOCOL_VERSION, PayloadMap, Span};
use lifeos_storage::Storage;
use uuid::Uuid;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 5 {
        eprintln!(
            "usage: kill_writer <db_path> <gen_uuid> <batch_uuid> <before-commit|after-commit>"
        );
        std::process::exit(2);
    }
    let db_path = PathBuf::from(&args[1]);
    let gen_id = Uuid::parse_str(&args[2]).expect("valid gen_id");
    let batch_id = Uuid::parse_str(&args[3]).expect("valid batch_id");
    let mode = args[4].as_str();

    let mut storage = Storage::open(&db_path).expect("open storage");
    let batch = Batch {
        protocol_version: PROTOCOL_VERSION,
        generation_id: gen_id,
        sequence: 2,
        batch_id,
        spans: vec![Span {
            start_offset_ms: 10_000,
            end_offset_ms: 20_000,
            coverage: Coverage::Observed,
            state_key: Some("focused".to_string()),
            subject_key: Some("app:editor".to_string()),
            payload_version: 1,
            payload: PayloadMap::new(),
            reason: None,
        }],
        markers: vec![],
    };

    match mode {
        "before-commit" => {
            storage
                .ingest_with_hook(&batch, 1_796_889_620_000, &mut || {
                    println!("READY");
                    std::io::stdout().flush().expect("flush stdout");
                    std::thread::sleep(Duration::from_secs(30));
                })
                .expect("ingest hook");
        }
        "after-commit" => {
            storage
                .ingest(&batch, 1_796_889_620_000)
                .expect("ingest commit");
            println!("COMMITTED");
            std::io::stdout().flush().expect("flush stdout");
            std::thread::sleep(Duration::from_secs(30));
        }
        other => {
            eprintln!("unknown mode: {other}");
            std::process::exit(2);
        }
    }
}
