//! Large-document benchmark (logic layer, no UI).
//! Run: cargo run --release -p eirvan-session --example large_doc_bench
use std::time::Instant;

fn generate(paragraphs: usize) -> String {
    let mut s = String::with_capacity(paragraphs * 120);
    for i in 0..paragraphs {
        if i % 100 == 0 {
            s.push_str(&format!("# 章节 {}\n\n", i / 100));
        }
        s.push_str(&format!(
            "第 {i} 段：这是用于性能基准的正文内容，包含 **粗体** 与 `代码`，还有一行续行。\n第二行继续写一些中文，模拟真实笔记的段落长度与标点。\n\n"
        ));
    }
    s
}

fn ms(d: std::time::Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

fn main() {
    for paragraphs in [1_000usize, 10_000, 33_000] {
        let text = generate(paragraphs);
        let lines = text.matches('\n').count();
        println!(
            "\n== {paragraphs} 段 / {lines} 行 / {:.2} MiB ==",
            text.len() as f64 / 1_048_576.0
        );
        // Open (.md decode + reconcile from empty)
        let t = Instant::now();
        let mut session = eirvan_session::Session::default();
        session.set_text(&text);
        println!("open/set_text initial : {:8.2} ms", ms(t.elapsed()));
        println!("blocks                : {}", session.blocks().len());

        // Keystroke: insert one char in the middle, 20 times alternating.
        let mut mid = text.len() / 2;
        while !text.is_char_boundary(mid) {
            mid += 1;
        }
        let mut edited = text.clone();
        edited.insert(mid, 'x');
        let mut times = Vec::new();
        for i in 0..20 {
            let target = if i % 2 == 0 { &edited } else { &text };
            let t = Instant::now();
            session.set_text(target);
            times.push(ms(t.elapsed()));
        }
        times.sort_by(|a, b| a.total_cmp(b));
        println!(
            "keystroke set_text    : median {:8.2} ms  max {:8.2} ms",
            times[times.len() / 2],
            times[times.len() - 1]
        );

        // Preview data prep: clone all block texts (what preview_pane did).
        let t = Instant::now();
        let mut total = 0usize;
        for _ in 0..20 {
            let blocks: Vec<std::sync::Arc<str>> =
                session.blocks().iter().map(|b| b.text.clone()).collect();
            total += blocks.len();
        }
        println!(
            "preview clone x20     : {:8.2} ms ({} blocks)",
            ms(t.elapsed()),
            total / 20
        );

        // Outline scan: what outline_panel did per frame.
        let t = Instant::now();
        let mut headings = 0usize;
        for _ in 0..20 {
            headings = session
                .blocks()
                .iter()
                .filter(|block| {
                    let line = block.text.lines().next().unwrap_or("").trim_start();
                    let level = line.chars().take_while(|ch| *ch == '#').count();
                    (1..=6).contains(&level) && line[level..].starts_with(' ')
                })
                .count();
        }
        println!(
            "outline scan x20      : {:8.2} ms ({} headings)",
            ms(t.elapsed()),
            headings
        );

        // Cached frame prep: preview snapshot + outline are keyed
        // by session revision, so a window-move frame only clones
        // three Arcs instead of rescanning/cloning every block.
        let snapshot: std::sync::Arc<Vec<std::sync::Arc<str>>> =
            std::sync::Arc::new(session.blocks().iter().map(|b| b.text.clone()).collect());
        let t = Instant::now();
        let mut total = 0usize;
        for _ in 0..20 {
            let hit = snapshot.clone();
            total += hit.len();
        }
        println!(
            "cached snapshot x20   : {:8.3} ms ({} blocks)",
            ms(t.elapsed()),
            total / 20
        );

        // Frame/keystroke prep the shell used to pay on top of
        // set_text (2026-12-31 third pass): the status bar joined
        // the whole document twice and scanned it for the word
        // count on EVERY render (animation/resize frames too),
        // a source keystroke joined it again to compare and
        // scanned it for writing stats, and a preview keystroke
        // joined it twice more before set_text + set_value.
        let mut times = Vec::new();
        for _ in 0..20 {
            let t = Instant::now();
            let total_text = session.text();
            let (_, words) = eirvan_document::word_count(&total_text);
            let _selection_text = total_text.clone();
            std::hint::black_box(words);
            times.push(ms(t.elapsed()));
        }
        times.sort_by(|a, b| a.total_cmp(b));
        println!(
            "status-bar frame prep : median {:8.2} ms (join x2 + scan)",
            times[times.len() / 2]
        );
        let mut times = Vec::new();
        for i in 0..20 {
            let target = if i % 2 == 0 { &edited } else { &text };
            let t = Instant::now();
            let changed = session.text() != *target;
            session.set_text(target);
            let (_, words) = eirvan_document::word_count(target);
            std::hint::black_box((changed, words));
            times.push(ms(t.elapsed()));
        }
        times.sort_by(|a, b| a.total_cmp(b));
        println!(
            "source keystroke total: median {:8.2} ms (join-compare + set_text + scan)",
            times[times.len() / 2]
        );
        let mut times = Vec::new();
        for i in 0..20 {
            let t = Instant::now();
            let blocks = session.blocks();
            let index = blocks.len() / 2;
            let edited_block = if i % 2 == 0 {
                "改过的段落，带 **粗体**。\n\n".to_owned()
            } else {
                blocks[index].text.to_string()
            };
            let capacity: usize =
                blocks.iter().map(|b| b.text.len()).sum::<usize>() + edited_block.len();
            let mut joined = String::with_capacity(capacity);
            for (j, block) in blocks.iter().enumerate() {
                if j == index {
                    joined.push_str(&edited_block);
                    continue;
                }
                joined.push_str(&block.text);
            }
            if joined != session.text() {
                session.set_text(&joined);
            }
            std::hint::black_box(joined.len());
            times.push(ms(t.elapsed()));
        }
        times.sort_by(|a, b| a.total_cmp(b));
        println!(
            "preview keystroke prep: median {:8.2} ms (join x2 + set_text, excl. set_value)",
            times[times.len() / 2]
        );
        // New paths: word count over blocks (no join) and the
        // revision-cached count the status bar now reads.
        let mut times = Vec::new();
        for _ in 0..20 {
            let t = Instant::now();
            let (_, words) = session.word_count();
            std::hint::black_box(words);
            times.push(ms(t.elapsed()));
        }
        times.sort_by(|a, b| a.total_cmp(b));
        println!(
            "word_count over blocks: median {:8.2} ms (no join)",
            times[times.len() / 2]
        );
        let mut times = Vec::new();
        for i in 0..20 {
            let index = session.blocks().len() / 2;
            let edited_block = if i % 2 == 0 {
                "改过的段落，带 **粗体**。\n\n"
            } else {
                "第 16500 段：这是用于性能基准的正文内容，包含 **粗体** 与 `代码`，还有一行续行。\n第二行继续写一些中文，模拟真实笔记的段落长度与标点。\n\n"
            };
            let t = Instant::now();
            session.replace_block(index, false, edited_block);
            times.push(ms(t.elapsed()));
        }
        times.sort_by(|a, b| a.total_cmp(b));
        println!(
            "preview replace_block : median {:8.3} ms",
            times[times.len() / 2]
        );

        // Save .van (with a 20 MiB asset) and reopen.
        let dir = std::env::temp_dir().join("eirvan-bench");
        std::fs::create_dir_all(&dir).unwrap();
        let asset = dir.join("big.bin");
        std::fs::write(&asset, vec![7u8; 20 * 1024 * 1024]).unwrap();
        let link = session.add_asset(&asset).unwrap();
        let with_asset = format!("{text}\n{link}\n");
        session.set_text(&with_asset);
        let van = dir.join("bench.van");
        let t = Instant::now();
        let (rendered, _) = session.render_bytes(&van).unwrap();
        println!(
            "render_bytes .van     : {:8.2} ms ({} bytes)",
            ms(t.elapsed()),
            rendered.len()
        );
        drop(rendered);
        let t = Instant::now();
        session.save_as(&van).unwrap();
        println!("save .van (+20MiB)    : {:8.2} ms", ms(t.elapsed()));
        let t = Instant::now();
        let reopened = eirvan_session::Session::open(&van).unwrap();
        println!(
            "open .van (+20MiB)    : {:8.2} ms ({} blocks)",
            ms(t.elapsed()),
            reopened.blocks().len()
        );
        // Save again unchanged text (only version commit + rewrite).
        let mut reopened = reopened;
        let t = Instant::now();
        reopened.save().unwrap();
        println!("re-save .van          : {:8.2} ms", ms(t.elapsed()));
    }
}
