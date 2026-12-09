//! Manual smoke test of the CDP layer against a local page (not part of the test suite).
//! WRAPBOOK_CDP_URL=http://127.0.0.1:9799 cargo run --example cdp_smoke -- http://127.0.0.1:8791 /tmp/up.txt
use serde_json::json;
use std::time::Duration;
use wrapbook_cli::backend::Wrapbook;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (base, upload) = (&args[1], &args[2]);
    let mut wb = Wrapbook::connect().expect("connect");
    {
        let mut tab = wb.tab(&format!("{base}/form.html")).expect("tab");
        println!("url {}", tab.url().unwrap());
        tab.fill("[name=a]", "hello").unwrap();
        tab.fill("[name=t]", "multi\nline").unwrap();
        tab.select_option("[name=s]", "2").unwrap();
        tab.check("[name=c]").unwrap();
        tab.set_input_files("[name=up]", std::slice::from_ref(upload)).unwrap();
        println!("form {}", tab.form_data("#f").unwrap());
        println!("count {}", tab.count("input").unwrap());
        let st = tab.act_and_wait_response("() => document.querySelector('#post').click()", json!(null), "POST", "/api/thing", Duration::from_secs(10));
        println!("post status {st:?}");
        tab.act_and_wait_navigation("() => document.querySelector('#go').click()", json!(null), Duration::from_secs(10)).unwrap();
        println!("after nav {}", tab.url().unwrap());
        println!("eval {}", tab.eval("x => x * 2", json!(21)).unwrap());
        println!("js error -> {:?}", tab.eval("() => { throw new Error('boom') }", json!(null)).err().map(|e| e.message));
    }
    println!("wrapbook read (not logged in, expect AuthError or Cloudflare): {:?}", wb.get_html("/u/projects", None).err().map(|e| (e.kind, e.message)));
}
