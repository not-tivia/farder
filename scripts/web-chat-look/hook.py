"""Measuring version of the app: run in a throw-away branch, build, and NEVER commit to a branch that is pushed.
The service's hidden page then runs <data folder>/dev.js whenever that file changes and writes the answer to dev.out.
Use it to look (masked-copy.js), not to click or send. Afterwards: put the normal build back and delete dev.*"""
p='client/src-tauri/src/web_chats/mod.rs'; b=open(p).read()
o='        hear(s, &win, label == s.label, url);\n'; assert b.count(o)==1
b=b.replace(o,o+'''        if label == s.label { let w = win.clone(); std::thread::spawn(move || { let d = crate::commands::farder_data_dir(); let mut last = String::new(); loop {
            std::thread::sleep(std::time::Duration::from_millis(700));
            let Ok(js) = std::fs::read_to_string(d.join("dev.js")) else { continue };
            if js == last { continue } last = js.clone(); let d = d.clone();
            let _ = w.eval_with_callback(js, move |s| { let _ = std::fs::write(d.join("dev.out"), s); }); } }); }
'''); open(p,'w').write(b)
