//! Developer tool: `cargo run -p vt-texlog --example texlog_dump -- <log|blg|synctex> <project_root> [file line]`
//! Prints the parsed result as JSON.
use std::path::Path;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: texlog_dump <file.log|file.blg|file.synctex(.gz)|main.tex> <project_root> [file line]");
        std::process::exit(2);
    }
    let path = Path::new(&args[1]);
    let root = Path::new(&args[2]);
    let name = path.to_string_lossy().to_string();
    if name.contains(".synctex") {
        let t = std::time::Instant::now();
        let st = vt_texlog::SyncTex::load(path, root).expect("load synctex");
        eprintln!("loaded in {:?}: {:?}", t.elapsed(), st);
        if args.len() >= 5 && args[3] == "dbg" {
            print!("{}", st.debug_page(args[4].parse().expect("page")));
        } else if args.len() >= 7 && args[3] == "inv" {
            // texlog_dump <synctex> <root> inv <page> <x> <y>
            let (p, x, y): (u32, f64, f64) = (args[4].parse().expect("page"), args[5].parse().expect("x"), args[6].parse().expect("y"));
            match st.inverse(p, x, y) {
                Some(l) => println!("{}:{}", l.file.to_string_lossy().replace('\\', "/"), l.line),
                None => println!("none"),
            }
        } else if args.len() >= 5 {
            let line: u32 = args[4].parse().expect("line");
            let rects = st.forward(Path::new(&args[3]), line);
            println!("{}", serde_json::to_string_pretty(&rects).expect("json"));
            if let Some(r) = rects.first() {
                let loc = st.inverse(r.page, r.x + r.w / 2.0, r.y + r.h / 2.0);
                println!("inverse(center) = {loc:?}");
            }
        }
    } else if name.ends_with(".tex") {
        let wc = vt_texlog::count_project(root, path).expect("count");
        println!("{}", serde_json::to_string_pretty(&wc).expect("json"));
    } else {
        let bytes = std::fs::read(path).expect("read");
        let text = String::from_utf8_lossy(&bytes);
        if name.ends_with(".blg") {
            let e = vt_texlog::parse_bibtex_log(&text, root);
            println!("{}", serde_json::to_string_pretty(&e).expect("json"));
        } else {
            let s = vt_texlog::parse_latex_log(&text, root);
            println!("{}", serde_json::to_string_pretty(&s).expect("json"));
        }
    }
}
