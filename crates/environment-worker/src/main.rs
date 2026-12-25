use cc_switch_environment_worker::{Manifest, Request, Worker};
use serde_json::json;
use std::io::{self, BufRead, Write};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len()!=3 || args[1]!="--manifest" { std::process::exit(2); }
    let worker = std::fs::read(&args[2]).ok().filter(|b|b.len()<=1_000_000)
        .and_then(|b|serde_json::from_slice::<Manifest>(&b).ok()).and_then(|m|Worker::new(m).ok());
    let Some(worker) = worker else { eprintln!("Invalid or unavailable sandbox manifest");std::process::exit(2); };
    let mut input = io::stdin().lock(); let mut output = io::stdout().lock();
    loop {
        let mut line = Vec::new();
        // A malicious peer cannot allocate an unbounded JSON line.
        let read = io::Read::take(&mut input,1_000_002).read_until(b'\n',&mut line);
        if !matches!(read,Ok(n) if n>0) {break;}
        if line.len()>1_000_000 {break;}
        let response = match serde_json::from_slice::<Request>(&line) {
            Ok(request) => match worker.dispatch(&request) {
                Ok(data)=>json!({"version":1,"requestId":request.request_id,"ok":true,"data":data}),
                Err(error)=>json!({"version":1,"requestId":request.request_id,"ok":false,"error":error.0}),
            },
            Err(_)=>json!({"version":1,"requestId":"","ok":false,"error":"invalid_request"}),
        };
        if writeln!(output,"{response}").and_then(|_|output.flush()).is_err(){break;}
    }
}
