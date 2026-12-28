//! 大文件性能基准：10 万行文档的打开/搜索/标签/双链/保存耗时。
//! 运行：cargo run --release -p eirvan-workspace --example large_file_bench
//! 性能预算（2026-12-28 用户定）：10 万行内打开可正常运转、负载不大。

use std::time::Instant;

use eirvan_workspace::{parse_tags, parse_wiki_links, Workspace};

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

fn main() {
    let dir = std::env::temp_dir().join("eirvan-large-bench");
    let _ = std::fs::remove_dir_all(&dir);
    let mut ws = Workspace::create(&dir, "基准").unwrap();

    // 生成 10 万行：中文正文 + 周期性标签/双链，贴近真实笔记
    let mut content = String::with_capacity(4_500_000);
    for i in 1..=100_000u32 {
        content.push_str(&format!(
            "第 {i} 行：这是一段中文正文，用于测试大文件打开与搜索性能。"
        ));
        if i % 1000 == 0 {
            content.push_str(" #工作/项目 [[Welcome]]");
        }
        content.push('\n');
    }
    println!(
        "文档：100000 行，{:.2} MB",
        content.len() as f64 / 1_000_000.0
    );

    let t = Instant::now();
    let id = ws.create_document("十万行", &content).unwrap();
    println!("创建+保存+快照：{:.1} ms", ms(t));

    let t = Instant::now();
    let loaded = ws.read_document(id).unwrap();
    println!("打开读取：{:.1} ms（{} 字节）", ms(t), loaded.len());

    let t = Instant::now();
    let hits = ws.search("性能");
    println!(
        "首次搜索「性能」（含建索引）：{:.1} ms，命中文档 {} 篇",
        ms(t),
        hits.len()
    );

    let t = Instant::now();
    let hits = ws.search("性能");
    println!(
        "索引搜索「性能」：{:.1} ms，命中文档 {} 篇",
        ms(t),
        hits.len()
    );

    let t = Instant::now();
    let hits = ws.search("不存在的关键词xyz");
    println!(
        "索引搜索无结果：{:.1} ms，命中文档 {} 篇",
        ms(t),
        hits.len()
    );

    let t = Instant::now();
    let tags = parse_tags(&loaded);
    println!("标签解析：{:.1} ms，{} 个标签", ms(t), tags.len());

    let t = Instant::now();
    let links = parse_wiki_links(&loaded);
    println!("双链解析：{:.1} ms，{} 条", ms(t), links.len());

    let t = Instant::now();
    let mut edited = loaded.clone();
    edited.push_str("追加一行。\n");
    ws.save_document(id, &edited).unwrap();
    println!("改后保存+快照：{:.1} ms", ms(t));

    let t = Instant::now();
    let ws2 = Workspace::open(&dir).unwrap();
    println!(
        "重新打开工作空间：{:.1} ms，{} 篇文档",
        ms(t),
        ws2.list_documents().len()
    );

    let t = Instant::now();
    let hits = ws2.search("性能");
    println!(
        "重开后搜索（读落盘索引）：{:.1} ms，命中文档 {} 篇",
        ms(t),
        hits.len()
    );
}
