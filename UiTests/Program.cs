using System;
using System.IO;
using System.Linq;
using Avalonia;
using Avalonia.Headless;
using Avalonia.Input;
using Avalonia.Threading;
using Droping;
using Droping.Core;

AppBuilder.Configure<App>().UseSkia().UseHeadless(new AvaloniaHeadlessPlatformOptions { UseHeadlessDrawing = false }).SetupWithoutStarting();

int failed = 0;
var shots = Directory.CreateDirectory(args.Length > 0 ? args[0] : "shots").FullName;
var window = new MainWindow();
window.Show();
var doc = window.Document;

void Pump() { for (int i = 0; i < 3; i++) { Dispatcher.UIThread.RunJobs(); AvaloniaHeadlessPlatform.ForceRenderTimerTick(); } }
void Check(string name, bool ok) { Console.WriteLine($"{(ok ? "通过" : "失败")}  {name}"); if (!ok) { failed++; Console.WriteLine("---\n" + doc.Markdown + "---"); } }
void Shot(string name) { Pump(); window.CaptureRenderedFrame()?.Save(Path.Combine(shots, name + ".png")); }
void Type(string text) { foreach (var c in text) { window.KeyTextInput(c.ToString()); Pump(); } }
void Press(PhysicalKey key, RawInputModifiers mods = RawInputModifiers.None) { window.KeyPressQwerty(key, mods); window.KeyReleaseQwerty(key, mods); Pump(); }
void Fresh() { doc.Load(""); Pump(); var v = doc.Views.First(); doc.Current = v; v.Focus(0); Pump(); }

Pump();
Shot("1-welcome");
Check("编辑区每个块都没有标记符号", doc.Blocks.All(b => !b.Text.StartsWith('#') && !b.Text.Contains("**") && !b.Text.Contains("```")));
Check("代码块有可视化视图", doc.Views.OfType<CodeBlockView>().Count() == 1);

Fresh(); Type("# "); Type("Title"); Press(PhysicalKey.Enter); Type("a **bold** b");
Check("输入标题和加粗", doc.Markdown == "# Title\n\na **bold** b\n");
Check("加粗后文字里没有星号", doc.Blocks[1].Text == "a bold b");

Fresh(); Type("- "); Type("one"); Press(PhysicalKey.Enter); Type("two"); Press(PhysicalKey.Tab); Press(PhysicalKey.Enter); Press(PhysicalKey.Enter);
Check("列表缩进与续行", doc.Markdown.StartsWith("- one\n  - two\n"));

Fresh(); Type("ab"); Press(PhysicalKey.ArrowLeft); Press(PhysicalKey.Enter);
Check("回车拆分段落", doc.Markdown == "a\n\nb\n");
Press(PhysicalKey.Backspace);
Check("退格合并段落", doc.Markdown == "ab\n");

Fresh(); Type("```"); Press(PhysicalKey.Enter);
Check("三个反引号变成代码框", doc.Views.OfType<CodeBlockView>().Count() == 1);
var code = doc.Views.OfType<CodeBlockView>().First();
code.Picker.Flyout!.ShowAt(code.Picker); Pump();
code.Picker.Search.Text = "pyth"; Pump();
Shot("2-language-search");
Check("语言可搜索", code.Picker.List.Items.Cast<CodeLanguage>().First().Id == "python");
code.Picker.Commit(); Pump();
Check("选择语言生效", code.Block.Language == "python");
code.Focus(0); Pump(); Type("pri");
Shot("3-completion");
Check("代码框弹出补全", code.Popup != null);
Press(PhysicalKey.Enter);
Check("回车接受补全", code.Block.Text == "print");
Press(PhysicalKey.Enter, RawInputModifiers.Control); Type("after");
Check("Ctrl+Enter 跳出代码框", doc.Markdown == "```python\nprint\n```\n\nafter\n");
doc.Commit();
Press(PhysicalKey.Z, RawInputModifiers.Control);
Check("撤销", !doc.Markdown.Contains("after"));

doc.Load("# 样式展示\n\n**加粗**、*斜体*、~~删除~~、`code` 和[链接](https://example.com)。\n\n- 项目一\n  - 子项目\n1. 第一\n2. 第二\n- [x] 已完成\n\n> 引用内容\n\n---\n\n| 名称 | 说明 |\n|---|---|\n| A | B |\n\n```java\npublic class Demo {\n    static int add(int a, int b) { return a + b; }\n}\n```\n");
Shot("4-styles");
return failed;
