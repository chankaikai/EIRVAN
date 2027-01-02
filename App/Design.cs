using System;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Media;
using Avalonia.Styling;

namespace Droping;

/// <summary>按苹果人机界面指南取值：系统色、文字层级、8 点栅格。</summary>
public static class Design
{
    public static readonly IBrush Label = Brush.Parse("#1D1D1F");
    public static readonly IBrush Secondary = Brush.Parse("#6E6E73");
    public static readonly IBrush Tertiary = Brush.Parse("#AEAEB2");
    public static readonly IBrush Accent = Brush.Parse("#007AFF");
    public static readonly IBrush Sidebar = Brush.Parse("#F5F5F7");
    public static readonly IBrush Fill = Brush.Parse("#F2F2F7");
    public static readonly IBrush Hover = Brush.Parse("#E8E8ED");
    public static readonly IBrush Separator = Brush.Parse("#E5E5EA");
    public static readonly FontFamily Ui = new("SF Pro Text, Segoe UI Variable Text, Segoe UI, Microsoft YaHei UI");
    public static readonly FontFamily Mono = new("SF Mono, Cascadia Code, Consolas, Microsoft YaHei UI");

    public static Button PlainButton(object content, Action click)
    {
        var button = new Button
        {
            Content = content, Background = Brushes.Transparent, Foreground = Label,
            Padding = new Thickness(10, 5), CornerRadius = new CornerRadius(6), FontSize = 13,
            Focusable = false
        };
        button.Click += (_, _) => click();
        return button;
    }

    public static Styles Styles()
    {
        var styles = new Styles();
        // 列表选中项：圆角、系统蓝
        var item = new Style(s => s.OfType<ListBoxItem>());
        item.Setters.Add(new Setter(ListBoxItem.CornerRadiusProperty, new CornerRadius(6)));
        item.Setters.Add(new Setter(ListBoxItem.PaddingProperty, new Thickness(10, 5)));
        item.Setters.Add(new Setter(ListBoxItem.MinHeightProperty, 28.0));
        styles.Add(item);
        return styles;
    }
}
