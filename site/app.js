"use strict";
/* EIRVAN 官网脚本。无第三方代码；用户输入一律走 textContent / DOM 节点构建，不拼 HTML 字符串。 */

/* 主题：脚本在 <head> 同步执行，首帧前定好深浅色，避免闪烁 */
(function initTheme() {
  var root = document.documentElement;
  root.classList.add("js");
  var saved = null;
  try { saved = localStorage.getItem("eirvan-site-theme"); } catch (e) { /* 隐私模式 */ }
  if (saved === "dark" || saved === "light") {
    root.setAttribute("data-theme", saved);
  } else if (window.matchMedia && matchMedia("(prefers-color-scheme: dark)").matches) {
    root.setAttribute("data-theme", "dark");
  } else {
    root.setAttribute("data-theme", "light");
  }
  var meta = document.querySelector('meta[name="theme-color"]');
  if (meta) meta.setAttribute("content",
    root.getAttribute("data-theme") === "dark" ? "#0b1511" : "#eef4ef");
})();

document.addEventListener("DOMContentLoaded", function () {
  var reduced = window.matchMedia &&
    matchMedia("(prefers-reduced-motion: reduce)").matches;

  /* ---------- 访问/下载计数（只报类型，不带任何访客信息；失败静默） ---------- */
  var STATS_URL = "https://eirvan-api.kaikai122148.workers.dev/visit";
  var STATUS_URL = "https://eirvan-api.kaikai122148.workers.dev/public/status";
  /* 推广渠道：?ch=xxx 首次落地存进 sessionStorage，之后同会话的
     访问/下载计数都带上 channel；只收短标识，别的忽略。 */
  var channel = "";
  try {
    var fromUrl = (new URLSearchParams(window.location.search).get("ch") || "")
      .toLowerCase();
    if (/^[a-z0-9_-]{1,32}$/.test(fromUrl)) {
      sessionStorage.setItem("eirvan-channel", fromUrl);
    }
    channel = (sessionStorage.getItem("eirvan-channel") || "").toLowerCase();
    if (!/^[a-z0-9_-]{1,32}$/.test(channel)) channel = "";
  } catch (e) { channel = ""; }
  function ping(kind) {
    var body = { kind: kind };
    if (channel) body.channel = channel;
    var payload = JSON.stringify(body);
    try {
      if (navigator.sendBeacon &&
          navigator.sendBeacon(STATS_URL, new Blob([payload], { type: "text/plain" }))) {
        return;
      }
    } catch (e) { /* 落到 fetch 兜底 */ }
    if (window.fetch) {
      fetch(STATS_URL, {
        method: "POST",
        headers: { "Content-Type": "text/plain" },
        body: payload,
        keepalive: true,
        credentials: "omit",
        referrerPolicy: "no-referrer"
      }).catch(function () { /* 计数失败不打扰访客 */ });
    }
  }
  var viewPinged = false;
  if (!viewPinged) { viewPinged = true; ping("view"); }
  document.querySelectorAll("[data-download]").forEach(function (el) {
    el.addEventListener("click", function () { ping("download"); });
  });

  /* ---------- 服务器维护横幅（/public/status；失败静默） ---------- */
  if (window.fetch) {
    fetch(STATUS_URL, {
      credentials: "omit",
      referrerPolicy: "no-referrer"
    }).then(function (r) { return r.ok ? r.json() : null; })
      .then(function (data) {
        /* 入口开关：登录/注册入口显隐（默认全显示，只有明确
           false 才藏；已登录不受影响，这里只是导航入口） */
        var vis = (data && data.entry_visibility) || {};
        var showLogin = vis.show_login !== false;
        var showRegister = vis.show_register !== false;
        document.querySelectorAll("[data-account-entry]").forEach(function (el) {
          if (!showLogin && !showRegister) el.hidden = true;
          else if (!showRegister) el.textContent = "登录";
          else if (!showLogin) el.textContent = "注册";
        });
        var maintenance = data && data.maintenance;
        if (!maintenance || maintenance.enabled !== true) return;
        var banner = document.getElementById("maintenanceBanner");
        if (!banner) return;
        var message = typeof maintenance.message === "string"
          ? maintenance.message.slice(0, 300) : "";
        banner.textContent = message
          ? "服务器维护中：" + message
          : "服务器维护中，部分在线功能暂时不可用，稍后再来。";
        banner.hidden = false;
      }).catch(function () { /* 状态拉不到就不显示，不打扰访客 */ });
  }

  /* ---------- 深浅色切换 ---------- */
  var themeBtn = document.getElementById("themeBtn");
  if (themeBtn) {
    themeBtn.addEventListener("click", function () {
      var root = document.documentElement;
      var next = root.getAttribute("data-theme") === "dark" ? "light" : "dark";
      root.setAttribute("data-theme", next);
      try { localStorage.setItem("eirvan-site-theme", next); } catch (e) { /* 忽略 */ }
      var meta = document.querySelector('meta[name="theme-color"]');
      if (meta) meta.setAttribute("content", next === "dark" ? "#0b1511" : "#eef4ef");
    });
  }

  /* ---------- 最新版本号 + 安装包直链（GitHub API，失败就保持静态文案） ----------
     下载只推安装版：从最新 release 的资产里找
     EIRVAN-Setup-<版本>.exe，把 GitHub 下载按钮指到它的直链；
     裸 exe / .bsdiff 是软件内更新载荷，永不作为下载入口。
     找不到安装包（旧 release 还没有）时保持静态 href
     （releases/latest 页面），不给访客一个 404 直链。 */
  if (window.fetch) {
    fetch("https://api.github.com/repos/chankaikai/EIRVAN/releases/latest", {
      headers: { "Accept": "application/vnd.github+json" }
    }).then(function (r) { return r.ok ? r.json() : null; })
      .then(function (data) {
        if (!data || typeof data.tag_name !== "string") return;
        var tag = data.tag_name.slice(0, 32);
        document.querySelectorAll("[data-version]").forEach(function (el) {
          el.textContent = tag;
        });
        var assets = Array.isArray(data.assets) ? data.assets : [];
        var setup = null;
        for (var i = 0; i < assets.length; i++) {
          var asset = assets[i];
          if (asset && typeof asset.name === "string" &&
              /^EIRVAN-Setup-[0-9][0-9A-Za-z.+-]*\.exe$/.test(asset.name) &&
              typeof asset.browser_download_url === "string") {
            setup = asset.browser_download_url;
            break;
          }
        }
        if (!setup) return;
        var parsed = null;
        try { parsed = new URL(setup); } catch (e) { parsed = null; }
        if (!parsed || parsed.protocol !== "https:" ||
            parsed.hostname !== "github.com") return;
        document.querySelectorAll("[data-download]").forEach(function (el) {
          if ((el.getAttribute("href") || "").indexOf("github.com") !== -1) {
            el.setAttribute("href", setup);
          }
        });
      }).catch(function () { /* 离线或限流：不打扰 */ });
  }

  /* ---------- 站点内容（下载地址/更新日志，服务器下发） ----------
     GET /site-content 返回 {download_url, changelog}：有
     download_url 就替换主下载按钮（GitHub 最新版那两个）的
     href，Gitee 镜像按钮不动；有 changelog 就在下载区上方
     渲染更新日志区。一律 textContent 建节点防 XSS，地址只认
     https；失败/为空静默回退静态文案。CSP connect-src 已含
     该域名（site/_headers）。 */
  if (window.fetch) {
    fetch("https://eirvan-api.kaikai122148.workers.dev/site-content", {
      headers: { "Accept": "application/json" },
      credentials: "omit",
      referrerPolicy: "no-referrer"
    }).then(function (r) { return r.ok ? r.json() : null; })
      .then(function (data) {
        if (!data || typeof data !== "object") return;
        if (typeof data.download_url === "string") {
          var url = data.download_url.trim();
          var parsed = null;
          try { parsed = new URL(url); } catch (e) { parsed = null; }
          if (parsed && parsed.protocol === "https:") {
            document.querySelectorAll("[data-download]").forEach(function (el) {
              if ((el.getAttribute("href") || "").indexOf("github.com") !== -1) {
                el.setAttribute("href", url);
              }
            });
          }
        }
        var lines = [];
        if (typeof data.changelog === "string") {
          lines = data.changelog.split(/\r?\n/);
        } else if (Array.isArray(data.changelog)) {
          data.changelog.forEach(function (item) {
            if (typeof item === "string") lines.push(item);
            else if (item && typeof item === "object") {
              var head = [item.version, item.title, item.date]
                .filter(function (v) { return typeof v === "string" && v.trim(); })
                .join(" · ");
              if (head) lines.push(head);
              if (typeof item.notes === "string") {
                item.notes.split(/\r?\n/).forEach(function (line) { lines.push(line); });
              }
            }
          });
        }
        /* 截断按整行取舍：行数/总字数超了就整行丢弃，
           不把一行切一半上屏；单行异常长才在词界处收尾。 */
        var kept = [], keptChars = 0;
        var trimmed = lines.map(function (line) { return line.trim(); })
          .filter(function (line) { return line.length > 0; });
        for (var li2 = 0; li2 < trimmed.length && kept.length < 100; li2++) {
          var line = trimmed[li2];
          if (line.length > 1000) {
            var cut = line.slice(0, 1000);
            var boundary = Math.max(cut.lastIndexOf(" "),
              cut.lastIndexOf("。"), cut.lastIndexOf("，"));
            line = (boundary > 200 ? cut.slice(0, boundary) : cut) + "…";
          }
          if (keptChars + line.length > 12000) break;
          kept.push(line); keptChars += line.length;
        }
        lines = kept;
        if (!lines.length) return;
        var host = document.getElementById("changelog");
        if (!host) {
          host = document.createElement("section");
          host.className = "section";
          host.id = "changelog";
          var download = document.getElementById("download");
          if (download && download.parentNode) {
            download.parentNode.insertBefore(host, download);
          } else {
            return;
          }
        }
        while (host.firstChild) host.removeChild(host.firstChild);
        var head = document.createElement("div");
        head.className = "sec-head";
        var heading = document.createElement("h2");
        heading.textContent = "更新日志";
        head.appendChild(heading);
        host.appendChild(head);
        var list = document.createElement("ul");
        list.className = "changelog-list";
        lines.forEach(function (line) {
          var li = document.createElement("li");
          li.textContent = line;
          list.appendChild(li);
        });
        host.appendChild(list);
      }).catch(function () { /* 服务器没配/离线：保持静态下载与文案 */ });
  }

  /* ---------- 滚动揭示（一次性，只动 transform/opacity） ---------- */
  var revealEls = document.querySelectorAll(".reveal");
  if (reduced || !("IntersectionObserver" in window)) {
    revealEls.forEach(function (el) { el.classList.add("visible"); });
  } else {
    var io = new IntersectionObserver(function (entries) {
      entries.forEach(function (entry) {
        if (entry.isIntersecting) {
          entry.target.classList.add("visible");
          io.unobserve(entry.target);
        }
      });
    }, { threshold: 0.12, rootMargin: "0px 0px -40px 0px" });
    revealEls.forEach(function (el) { io.observe(el); });
  }

  /* ---------- 所见即所得活演示 ----------
     焦点行显示原始 Markdown（textarea），其余行渲染。
     渲染只用 createElement + textContent，用户打什么都不会变成 HTML。 */
  var host = document.getElementById("editorLines");
  if (host) {
    var lines = [
      "# 所打即所见",
      "点进这一行，**标记**会原地展开；光标离开，==文字自己排好==。",
      "- [x] 扇形文件夹，悬浮展开",
      "- [ ] 在这里打一行你自己的话",
      "> 写字的地方，应该安静。"
    ];
    var focusIdx = -1;
    var userTouched = false;

    function appendInline(parent, text) {
      /* 支持 **粗体**、==高亮==、`代码`，其余原样文本 */
      var pattern = /(\*\*[^*]+\*\*|==[^=]+==|`[^`]+`)/g;
      var last = 0, m;
      while ((m = pattern.exec(text)) !== null) {
        if (m.index > last) {
          parent.appendChild(document.createTextNode(text.slice(last, m.index)));
        }
        var token = m[0], el;
        if (token.indexOf("**") === 0) {
          el = document.createElement("strong");
          el.textContent = token.slice(2, -2);
        } else if (token.indexOf("==") === 0) {
          el = document.createElement("mark");
          el.textContent = token.slice(2, -2);
        } else {
          el = document.createElement("code");
          el.textContent = token.slice(1, -1);
        }
        parent.appendChild(el);
        last = m.index + token.length;
      }
      if (last < text.length) {
        parent.appendChild(document.createTextNode(text.slice(last)));
      }
    }

    function renderLine(raw) {
      var div = document.createElement("div");
      div.className = "ed-line";
      var task = raw.match(/^- \[([ xX])\]\s?(.*)$/);
      if (/^#\s/.test(raw)) {
        div.classList.add("ed-h1");
        appendInline(div, raw.slice(2));
      } else if (/^##\s/.test(raw)) {
        div.classList.add("ed-h2");
        appendInline(div, raw.slice(3));
      } else if (/^>\s?/.test(raw)) {
        div.classList.add("ed-quote");
        appendInline(div, raw.replace(/^>\s?/, ""));
      } else if (task) {
        var done = task[1].toLowerCase() === "x";
        div.classList.add("ed-task");
        if (done) div.classList.add("done");
        var box = document.createElement("span");
        box.className = "ed-check" + (done ? " done" : "");
        box.textContent = done ? "✓" : "";
        box.setAttribute("aria-hidden", "true");
        var label = document.createElement("span");
        label.className = "ed-task-text";
        appendInline(label, task[2]);
        div.appendChild(box);
        div.appendChild(label);
      } else if (/^-\s/.test(raw)) {
        div.classList.add("ed-list");
        appendInline(div, raw.slice(2));
      } else {
        appendInline(div, raw);
      }
      return div;
    }

    function autoGrow(ta) {
      ta.style.height = "auto";
      ta.style.height = ta.scrollHeight + "px";
    }

    function render(focusCaret) {
      while (host.firstChild) host.removeChild(host.firstChild);
      lines.forEach(function (raw, i) {
        if (i === focusIdx) {
          var ta = document.createElement("textarea");
          ta.className = "ed-edit";
          ta.rows = 1;
          ta.value = raw;
          ta.setAttribute("aria-label", "编辑这一行的 Markdown");
          ta.addEventListener("input", function () {
            lines[i] = ta.value;
            autoGrow(ta);
          });
          ta.addEventListener("keydown", function (ev) {
            if (ev.key === "Enter") {
              ev.preventDefault();
              var pos = ta.selectionStart;
              lines[i] = ta.value.slice(0, pos);
              lines.splice(i + 1, 0, ta.value.slice(pos));
              focusIdx = i + 1;
              render(0);
            } else if (ev.key === "Backspace" && ta.selectionStart === 0 &&
                       ta.selectionEnd === 0 && i > 0) {
              ev.preventDefault();
              var caret = lines[i - 1].length;
              lines[i - 1] += lines[i];
              lines.splice(i, 1);
              focusIdx = i - 1;
              render(caret);
            } else if (ev.key === "ArrowUp" && i > 0) {
              ev.preventDefault();
              focusIdx = i - 1;
              render(lines[focusIdx].length);
            } else if (ev.key === "ArrowDown" && i < lines.length - 1) {
              ev.preventDefault();
              focusIdx = i + 1;
              render(0);
            } else if (ev.key === "Escape") {
              ta.blur();
            }
          });
          ta.addEventListener("blur", function () {
            if (focusIdx === i) { focusIdx = -1; render(); }
          });
          host.appendChild(ta);
          autoGrow(ta);
          ta.focus();
          var caretPos = (typeof focusCaret === "number")
            ? Math.min(focusCaret, ta.value.length) : ta.value.length;
          ta.setSelectionRange(caretPos, caretPos);
        } else {
          var div = renderLine(raw);
          div.setAttribute("role", "button");
          div.setAttribute("tabindex", "0");
          div.setAttribute("aria-label", "点击编辑这一行：" + raw.slice(0, 40));
          (function (idx) {
            div.addEventListener("click", function () {
              userTouched = true;
              focusIdx = idx;
              render();
            });
            div.addEventListener("keydown", function (ev) {
              if (ev.key === "Enter" || ev.key === " ") {
                ev.preventDefault();
                userTouched = true;
                focusIdx = idx;
                render();
              }
            });
          })(i);
          host.appendChild(div);
        }
      });
    }

    render();

    /* 开场编排：官网自己打一行，展示标记折叠；用户一碰就停，减弱动效直接给成品 */
    var demoText = "这一行是官网自己打的——**你也可以改**。";
    if (reduced) {
      lines.push(demoText);
      render();
    } else {
      var typed = 0;
      var demoIdx = lines.length;
      lines.push("");
      render();
      /* 延迟起打，等标题入场落定；用户点击/聚焦演示区立刻停 */
      setTimeout(function () {
        var timer = setInterval(function () {
          if (userTouched || host.contains(document.activeElement)) {
            clearInterval(timer);
            return;
          }
          typed += 1;
          lines[demoIdx] = demoText.slice(0, typed);
          if (focusIdx === -1) render();
          if (typed >= demoText.length) clearInterval(timer);
        }, 55);
      }, 900);
    }
  }

  /* ---------- 反馈表单：校验后带内容跳 GitHub Issue ---------- */
  var form = document.getElementById("feedbackForm");
  if (form) {
    var title = document.getElementById("fbTitle");
    var body = document.getElementById("fbBody");
    var error = document.getElementById("formError");
    var count = document.getElementById("charCount");

    function updateCount() {
      count.textContent = body.value.length + " / 2000 字";
    }
    body.addEventListener("input", updateCount);
    updateCount();

    form.addEventListener("submit", function (ev) {
      var t = title.value.trim();
      var b = body.value.trim();
      var problem = "";
      if (t.length < 4) problem = "标题太短了，至少写 4 个字，说清是哪个功能。";
      else if (t.length > 120) problem = "标题超过 120 字了，细节写到下面。";
      else if (b.length < 10) problem = "具体情况至少写 10 个字：做了什么、期望什么、实际什么。";
      else if (b.length > 2000) problem = "内容超过 2000 字了，精简一下或分开发。";

      title.setAttribute("aria-invalid", t.length < 4 || t.length > 120 ? "true" : "false");
      body.setAttribute("aria-invalid", b.length < 10 || b.length > 2000 ? "true" : "false");

      if (problem) {
        ev.preventDefault();
        error.textContent = problem;
        (t.length < 4 ? title : body).focus();
        return;
      }
      error.textContent = "";
      ev.preventDefault();
      var url = "https://github.com/chankaikai/EIRVAN/issues/new" +
        "?title=" + encodeURIComponent(t) +
        "&body=" + encodeURIComponent(b);
      var win = window.open(url, "_blank");
      if (win) {
        try { win.opener = null; } catch (e) { /* 已打开即可 */ }
      } else {
        /* 弹窗被浏览器拦下：给一条可点的兜底链接，内容已带在地址里 */
        error.textContent = "浏览器拦下了新窗口，";
        var link = document.createElement("a");
        link.href = url;
        link.target = "_blank";
        link.rel = "noopener noreferrer";
        link.className = "text-link";
        link.textContent = "点这里打开 GitHub 反馈区";
        error.appendChild(link);
        error.appendChild(document.createTextNode("（填好的内容会带过去）。"));
      }
    });
  }
});
