using System;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.Media;
using Avalonia.Threading;

namespace Droping;

/// <summary>可搜索的语言下拉列表。输入筛选，上下键移动，回车确认。</summary>
public class LanguagePicker : Button
{
    protected override Type StyleKeyOverride => typeof(Button);

    public TextBox Search { get; } = new() { PlaceholderText = "搜索语言", FontSize = 13, CornerRadius = new CornerRadius(6) };
    public ListBox List { get; } = new() { Height = 280, Background = Brushes.Transparent, FontSize = 13 };
    public event Action<CodeLanguage>? Picked;
    readonly Flyout _flyout;

    public LanguagePicker()
    {
        Background = Brushes.Transparent;
        Foreground = Design.Secondary;
        FontSize = 12;
        Padding = new Thickness(8, 3);
        CornerRadius = new CornerRadius(6);

        var panel = new StackPanel { Width = 220, Spacing = 8 };
        panel.Children.Add(Search);
        panel.Children.Add(List);
        _flyout = new Flyout { Content = panel, Placement = PlacementMode.BottomEdgeAlignedRight };
        Flyout = _flyout;

        _flyout.Opened += (_, _) =>
        {
            Search.Text = "";
            Filter();
            Dispatcher.UIThread.Post(() => Search.Focus());
        };
        Search.TextChanged += (_, _) => Filter();
        Search.AddHandler(KeyDownEvent, OnSearchKey, RoutingStrategies.Tunnel);
        List.AddHandler(PointerReleasedEvent, (_, _) => Commit(), RoutingStrategies.Bubble, true);
    }

    public void Show(CodeLanguage language) => Content = $"{language.Name}  ⌄";

    public void Filter()
    {
        var found = Languages.Search(Search.Text ?? "");
        List.ItemsSource = found;
        List.SelectedIndex = found.Count > 0 ? 0 : -1;
    }

    void OnSearchKey(object? sender, KeyEventArgs e)
    {
        if (e.Key is Key.Down or Key.Up && List.ItemCount > 0)
        {
            List.SelectedIndex = Math.Clamp(List.SelectedIndex + (e.Key == Key.Down ? 1 : -1), 0, List.ItemCount - 1);
            List.ScrollIntoView(List.SelectedIndex);
            e.Handled = true;
        }
        else if (e.Key == Key.Enter)
        {
            Commit();
            e.Handled = true;
        }
    }

    public void Commit()
    {
        if (List.SelectedItem is not CodeLanguage language) return;
        _flyout.Hide();
        Picked?.Invoke(language);
    }
}
