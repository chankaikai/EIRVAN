//! 主窗口状态：标签页与侧栏。界面回调只调用这里，不自己写业务逻辑（手册 33.22）。

#[derive(Debug, Clone)]
pub struct Tab {
    pub title: String,
    pub text: String,
    pub dirty: bool,
}

#[derive(Debug)]
pub struct Shell {
    tabs: Vec<Tab>,
    active: usize,
    next: u32,
    pub left_open: bool,
    pub right_open: bool,
}

impl Default for Shell {
    fn default() -> Self {
        let mut s = Self {
            tabs: Vec::new(),
            active: 0,
            next: 0,
            left_open: true,
            right_open: false,
        };
        s.new_tab();
        s
    }
}

impl Shell {
    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    pub fn active(&self) -> usize {
        self.active
    }

    pub fn current(&self) -> &Tab {
        &self.tabs[self.active]
    }

    pub fn new_tab(&mut self) {
        self.next += 1;
        self.tabs.push(Tab {
            title: format!("未命名 {}", self.next),
            text: String::new(),
            dirty: false,
        });
        self.active = self.tabs.len() - 1;
    }

    pub fn select(&mut self, index: usize) {
        if index < self.tabs.len() {
            self.active = index;
        }
    }

    pub fn edit(&mut self, text: &str) {
        let tab = &mut self.tabs[self.active];
        if tab.text != text {
            tab.text = text.to_owned();
            tab.dirty = true;
        }
    }

    /// 关闭干净的标签。有未保存内容时返回 false，由界面请用户确认。
    pub fn close(&mut self, index: usize) -> bool {
        if self.tabs.get(index).is_none_or(|t| t.dirty) {
            return false;
        }
        self.discard(index);
        true
    }

    pub fn discard(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        self.tabs.remove(index);
        if self.tabs.is_empty() {
            self.new_tab();
        } else if self.active > index || self.active == self.tabs.len() {
            self.active -= 1;
        }
    }

    pub fn char_count(&self) -> usize {
        self.current()
            .text
            .chars()
            .filter(|c| !c.is_whitespace())
            .count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dirty_tab_is_not_closed_silently() {
        let mut s = Shell::default();
        s.edit("内容");
        assert!(!s.close(0));
        assert_eq!(s.current().text, "内容");
        s.discard(0);
        assert_eq!(s.tabs().len(), 1);
        assert!(s.current().text.is_empty());
    }

    #[test]
    fn active_tab_stays_put_when_earlier_tab_closes() {
        let mut s = Shell::default();
        s.new_tab();
        s.new_tab();
        s.select(1);
        assert!(s.close(0));
        assert_eq!(s.current().title, "未命名 2");
        assert!(s.close(1));
        assert_eq!(s.current().title, "未命名 2");
    }
}
