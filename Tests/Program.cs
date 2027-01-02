using System;
using System.Linq;
using Droping.Core;

int failed = 0;
void Check(string name, bool ok) { Console.WriteLine($"{(ok ? "通过" : "失败")}  {name}"); if (!ok) failed++; }
string Round(string md) => MarkdownFile.Serialize(MarkdownFile.Parse(md));

var doc = "# 标题 **粗**\n\n正文 *斜* `a*b` ~~删~~ [链接](https://example.com)\n\n- 一\n  - 二\n- [x] 完成\n1. 甲\n2. 乙\n\n> 引用\n> 第二行\n\n```python\nprint('# 不是标题')\n\nx = 1\n```\n\n---\n\n![图](a.png)\n\n| a | b |\n|:--|--:|\n| 1 | x\\|y |\n\n<div>原样</div>\n";
Check("整篇往返不变", Round(doc) == doc);
var blocks = MarkdownFile.Parse(doc);
Check("文字里没有标记", blocks[0].Text == "标题 粗" && blocks[1].Text == "正文 斜 a*b 删 链接");
Check("代码块内容与语言", blocks.Single(b => b.Kind == BlockKind.Code) is { Language: "python", Text: "print('# 不是标题')\n\nx = 1" });
foreach (var s in new[] { "**粗 *斜* 粗**", "***又粗又斜***", "2 \\* 3 \\* 4", "snake_case_name", "\\# 不是标题", "1\\. 不是列表", "\\- 不是列表" })
    Check($"往返 {s}", Round(s + "\n") == s + "\n");
Check("空文档", MarkdownFile.Parse("").Count == 1);

// 随机样式组合必须能原样读回
var random = new Random(7);
int bad = 0;
for (int n = 0; n < 3000; n++)
{
    var text = string.Concat(Enumerable.Range(0, 8).Select(_ => "甲乙丙丁"[random.Next(4)]));
    var map = new (Style, string?)[text.Length];
    for (int k = 0; k < 3; k++)
    {
        var style = new[] { Style.Bold, Style.Italic, Style.Strike }[k];
        if (random.Next(2) == 0) continue;
        int a = random.Next(8), b = random.Next(a, 8);
        for (int i = a; i <= b; i++) map[i].Item1 |= style;
    }
    var spans = Inline.Compress(map);
    var back = Inline.Parse(Inline.Serialize(text, spans));
    if (back.Text != text || !back.Spans.SequenceEqual(spans)) { if (bad++ < 5) Console.WriteLine($"  {Inline.Serialize(text, spans)} -> {back.Text} | {string.Join(',', back.Spans.Select(x => $"{x.Start}+{x.Length}:{x.Style}"))} 应为 {string.Join(',', spans.Select(x => $"{x.Start}+{x.Length}:{x.Style}"))}"); }
}
Check($"随机样式组合读回一致（不一致 {bad}/3000）", bad == 0);

var f = Inline.AutoFormat("a **粗**", 7);
Check("敲完 ** 自动加粗", f is { Open: 2, Close: 5, Marker: 2, Style: Style.Bold });
Check("乘号不触发斜体", Inline.AutoFormat("2*3*", 4) == null);
Check("未闭合的 ** 不触发斜体", Inline.AutoFormat("**粗*", 4) == null);
var sp = Inline.ApplyEdit(new() { new Span(0, 2, Style.Bold) }, 2, 0, 1, true);
Check("样式末尾输入延续", sp.Single().Length == 3);
Check("自动加粗后不延续", Inline.ApplyEdit(new() { new Span(0, 2, Style.Bold) }, 2, 0, 1, false).Single().Length == 2);
Check("切换加粗两次还原", Inline.Toggle(Inline.Toggle(new(), 4, 0, 4, Style.Bold), 4, 0, 4, Style.Bold).Count == 0);
Check("# 空格变标题", MarkdownFile.Shortcut("## ") is { Block: { Kind: BlockKind.Heading, Level: 2 }, Remove: 3 });

var engine = CompletionEngine.LoadFile(System.IO.Path.Combine(AppContext.BaseDirectory, "../../../../App/languages.json"));
string[] Sug(string lang, string code) => engine.Suggest(lang, code, code.Length).Select(x => x.Text).ToArray();
Check("Python 内置函数", Sug("py", "pri").Contains("print"));
Check("自定义函数", Sug("python", "def load_users():\n    pass\nloa").Contains("load_users"));
Check("自定义类", Sug("java", "class OrderService {}\nOrd").Contains("OrderService"));
Check("SQL 忽略大小写", Sug("sql", "sel").Contains("SELECT"));
Check("字符串内容不进候选", !Sug("python", "x = \"secretword\"\nsec").Contains("secretword"));
return failed;
