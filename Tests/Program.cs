using System;
using System.Linq;
using MdStudio.Core;

int failed = 0;
void Check(string name, bool ok) { Console.WriteLine($"{(ok ? "通过" : "失败")}  {name}"); if (!ok) failed++; }

var p = MarkdownParser.Parse(new[] { "## 标题", "> 引用", "  - 项目", "```python", "# 不是标题", "```", "正文" });
Check("标题级别", p[0].Kind == LineKind.Heading && p[0].Level == 2 && p[0].Prefix == 3);
Check("引用", p[1].Kind == LineKind.Quote && p[1].Prefix == 2);
Check("缩进列表", p[2].Kind == LineKind.Bullet && p[2].Indent == 2 && p[2].Prefix == 2);
Check("代码块内不解析标题", p[4].Kind == LineKind.Code && p[4].Language == "python" && p[4].FenceLine == 3);
Check("代码块结束", p[5].Kind == LineKind.FenceClose && p[6].Kind == LineKind.Text);

var s = MarkdownParser.Spans("有 **粗** 和 *斜* 和 `a*b*c`").ToList();
Check("行内样式", s.Select(x => x.Kind).SequenceEqual(new[] { SpanKind.Bold, SpanKind.Italic, SpanKind.InlineCode }));
Check("乘号不算斜体", !MarkdownParser.Spans("2 * 3 * 4").Any());

var engine = CompletionEngine.LoadFile(System.IO.Path.Combine(AppContext.BaseDirectory, "../../../../App/languages.json"));
string[] Sug(string lang, string code) => engine.Suggest(lang, code, code.Length).Select(x => x.Text).ToArray();
Check("Python 内置函数", Sug("py", "pri").Contains("print"));
Check("自定义函数", Sug("python", "def load_users():\n    pass\nloa").Contains("load_users"));
Check("自定义类", Sug("java", "class OrderService {}\nOrd").Contains("OrderService"));
Check("自定义变量", Sug("js", "const totalPrice = 1;\ntot").Contains("totalPrice"));
Check("SQL 忽略大小写", Sug("sql", "sel").Contains("SELECT"));
Check("未收录语言用块内标识符", Sug("lua", "local counter = 0\ncou").Contains("counter"));
Check("字符串内容不进候选", !Sug("python", "x = \"secretword\"\nsec").Contains("secretword"));
Check("数字开头不弹出", Sug("python", "12").Length == 0);
return failed;
