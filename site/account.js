/* EIRVAN 账号页：与软件同一套 /auth/* 接口。
   安全取舍：会话令牌只存 sessionStorage（关标签页即失效），
   不进 localStorage 长存；所有服务端文字用 textContent 上屏；
   人机验证图以 data: URL 图片加载，不把 SVG 塞进 DOM。 */
(function () {
  "use strict";
  var API = "https://eirvan-api.kaikai122148.workers.dev";

  /* ---------- 纯逻辑（可单测） ---------- */
  var WEAK = ["12345678","123456789","password","password1","qwerty123",
    "11111111","abc12345","admin123","88888888","66666666"];
  function emailOk(v) { return /^[^\s@]{1,64}@[^\s@]{1,190}\.[^\s@]{2,}$/.test(v || ""); }
  function passwordLevel(pw) {
    if (!pw) return 0;
    var classes = [/[a-z]/, /[A-Z]/, /\d/, /[^A-Za-z0-9]/]
      .filter(function (re) { return re.test(pw); }).length;
    var score = 0;
    if (pw.length >= 10) score++;
    if (pw.length >= 14) score++;
    if (classes >= 2) score++;
    if (classes >= 3) score++;
    if (WEAK.indexOf(pw.toLowerCase()) >= 0) score = Math.min(score, 1);
    return Math.max(pw.length ? 1 : 0, Math.min(4, score));
  }
  function passwordError(pw, email) {
    if (!pw || pw.length < 10) return "密码至少 10 位";
    if (pw.length > 128) return "密码最多 128 位";
    var classes = [/[a-z]/, /[A-Z]/, /\d/, /[^A-Za-z0-9]/]
      .filter(function (re) { return re.test(pw); }).length;
    if (classes < 2) return "字母、数字、符号至少混两种";
    if (WEAK.indexOf(pw.toLowerCase()) >= 0) return "这个密码太常见了，换一个";
    var local = (email || "").split("@")[0];
    if (local && local.length >= 4 &&
        pw.toLowerCase().indexOf(local.toLowerCase()) >= 0)
      return "密码里别带邮箱名";
    return "";
  }
  /* 字母头像首字：与软件同一规则（薄荷底白字，
     默认 Eirid_ 用户名显示 E） */
  function avatarInitial(username) {
    var first = String(username || "").trim().charAt(0);
    return first ? first.toUpperCase() : "E";
  }
  function usernameError(name) {
    name = String(name || "").trim();
    if (!/^[\p{L}\p{N}_-]{2,24}$/u.test(name))
      return "用户名应为 2 到 24 个字，只能用中文、字母、数字、下划线和连字符";
    return "";
  }
  /* 入口开关：只有明确 false 才藏，缺失/拉不到都按显示 */
  function entryVisibility(data) {
    var v = (data && data.entry_visibility) || {};
    return {
      show_login: v.show_login !== false,
      show_register: v.show_register !== false,
      show_activation: v.show_activation !== false
    };
  }
  function normAngle(deg) { return ((deg % 360) + 360) % 360; }
  function angleDiff(a, b) {
    var d = Math.abs(normAngle(a) - normAngle(b));
    return d > 180 ? 360 - d : d;
  }
  if (typeof module !== "undefined" && module.exports) {
    module.exports = { emailOk: emailOk, passwordLevel: passwordLevel,
      passwordError: passwordError, normAngle: normAngle, angleDiff: angleDiff,
      avatarInitial: avatarInitial, usernameError: usernameError,
      entryVisibility: entryVisibility };
    return;
  }

  /* ---------- 主题（跟随官网） ---------- */
  var root = document.documentElement;
  root.classList.add("js");
  function syncThemeColor() {
    var meta = document.querySelector('meta[name="theme-color"]');
    if (meta) meta.setAttribute("content",
      root.getAttribute("data-theme") === "dark" ? "#0b1511" : "#eef4ef");
  }
  try {
    var saved = localStorage.getItem("eirvan-site-theme");
    if (saved === "dark" || saved === "light")
      root.setAttribute("data-theme", saved);
    else if (window.matchMedia("(prefers-color-scheme: dark)").matches)
      root.setAttribute("data-theme", "dark");
    else root.setAttribute("data-theme", "light");
  } catch (e) { /* 隐私模式 */ }
  syncThemeColor();
  document.getElementById("themeBtn").addEventListener("click", function () {
    var next = root.getAttribute("data-theme") === "dark" ? "light" : "dark";
    root.setAttribute("data-theme", next);
    syncThemeColor();
    try { localStorage.setItem("eirvan-site-theme", next); } catch (e) {}
  });

  /* 推广渠道：账号页也捕获 ?ch=（与官网同一 sessionStorage 键、
     同一正则，和服务端 cleanChannel 对齐），回官网计数能带上。 */
  try {
    var chFromUrl = (new URLSearchParams(window.location.search)
      .get("ch") || "").toLowerCase();
    if (/^[a-z0-9_-]{1,32}$/.test(chFromUrl))
      sessionStorage.setItem("eirvan-channel", chFromUrl);
  } catch (e) { /* 隐私模式忽略 */ }

  /* ---------- 工具 ---------- */
  function $(id) { return document.getElementById(id); }
  function token() {
    try {
      return sessionStorage.getItem("eirvan-token") ||
        localStorage.getItem("eirvan-token") || "";
    } catch (e) { return ""; }
  }
  /* 记住我：勾选存 localStorage（30 天会话），不勾只存本标签页 */
  function setToken(t, remember) {
    try {
      sessionStorage.removeItem("eirvan-token");
      localStorage.removeItem("eirvan-token");
      if (t) (remember ? localStorage : sessionStorage)
        .setItem("eirvan-token", t);
    } catch (e) {}
  }
  /* 登录后跳回来源：只接受本站相对路径，防开放重定向 */
  function nextPath() {
    try {
      var n = new URLSearchParams(location.search).get("next") || "";
      if (/^\/(?!\/)/.test(n) && n.indexOf("\\") < 0) return n;
    } catch (e) {}
    return "";
  }
  // Errors are classified so the user (and the console) can tell
  // apart: our own timeout, a network/CORS failure, an HTTP error
  // status, and a non-JSON body. Lumping them into "网络不太好"
  // once hid a server-side 500 behind a misleading message.
  function apiError(kind, message, status) {
    var err = new Error(message);
    err.kind = kind;
    if (status) err.status = status;
    return err;
  }
  function api(path, opts) {
    opts = opts || {};
    var headers = { "content-type": "application/json" };
    if (opts.auth && token()) headers.authorization = "Bearer " + token();
    // Hard timeout: a hung request must surface as an error the
    // user can retry, never an endless "正在验证/请稍等".
    var timeoutMs = opts.timeoutMs || 15000;
    var ctrl = typeof AbortController !== "undefined"
      ? new AbortController() : null;
    var timedOut = false;
    var timer = ctrl ? setTimeout(function () {
      timedOut = true; ctrl.abort();
    }, timeoutMs) : null;
    return fetch(API + path, {
      method: opts.method || "POST",
      headers: headers,
      body: opts.body ? JSON.stringify(opts.body) : undefined,
      credentials: "omit",
      referrerPolicy: "no-referrer",
      signal: ctrl ? ctrl.signal : undefined,
    }).then(function (r) {
      if (timer) clearTimeout(timer);
      return r.text().then(function (text) {
        var data = null;
        try { data = text ? JSON.parse(text) : {}; } catch (e) {}
        if (data === null || typeof data !== "object") {
          console.error("api", path, "HTTP", r.status, "non-JSON body");
          return { ok: false, _status: r.status,
            error: "服务器返回了看不懂的内容（HTTP " + r.status +
              "），请稍后重试" };
        }
        data._status = r.status;
        if (!r.ok && !data.error) {
          console.error("api", path, "HTTP", r.status, "no error field");
          data.error = r.status >= 500
            ? "服务器出了点问题（HTTP " + r.status + "），请稍后重试"
            : "请求没成功（HTTP " + r.status + "），请重试";
        }
        if (!r.ok)
          console.error("api", path, "HTTP", r.status, data.error);
        return data;
      });
    }, function (err) {
      if (timer) clearTimeout(timer);
      if (timedOut || (err && err.name === "AbortError")) {
        console.error("api", path, "timeout after", timeoutMs, "ms");
        throw apiError("timeout",
          "服务器响应太慢（超过 " + Math.round(timeoutMs / 1000) +
          " 秒），请重试");
      }
      console.error("api", path, "network failure", err && err.message);
      throw apiError("network",
        "连不上服务器，检查网络后重试（也可能是当前网络拦了请求）");
    });
  }
  function showError(form, msg) {
    var el = form.querySelector(".form-error");
    el.textContent = msg || "";
    el.hidden = !msg;
  }
  function fieldMsg(input, msg, kind) {
    var field = input.closest(".field");
    if (!field) return;
    var el = field.querySelector(".field-msg");
    if (el) { el.textContent = msg || ""; el.className = "field-msg " + (kind || ""); }
    input.setAttribute("aria-invalid", kind === "bad" ? "true" : "false");
  }
  function busy(btn, on, label) {
    btn.disabled = on;
    if (label) btn.textContent = on ? "请稍等…" : label;
  }

  /* ---------- 人机验证组件（自建兜底：旋转/滑块/顺序点击） ----------
     只在提交后的弹层里出现；没有确认按钮：旋转/滑块松手、
     顺序点满、算术回车或失焦即自动校验，通过回调 onPass
     由弹层关闭并自动继续提交。 */
  function makeSelfCaptcha(slot, purpose, onPass, notice) {
    var state = { id: "", kind: "random", angle: 0, ready: false,
                  track: [], clicks: [], dragStart: 0,
                  passed: false, pass: "", verifying: false,
                  needClicks: 0, mathFilled: false, verifyTimer: null,
                  cancelled: false, loadSeq: 0, teardown: null,
                  mathInput: null, preserveMath: "" };
    slot.hidden = false;
    slot.textContent = "";
    var box = document.createElement("div"); box.className = "captcha";
    var title = document.createElement("p"); title.className = "captcha-title";
    var hint = document.createElement("p"); hint.className = "captcha-hint";
    var bodyEl = document.createElement("div");
    var status = document.createElement("p");
    status.className = "captcha-status";
    status.setAttribute("aria-live", "polite");
    var passedRow = document.createElement("div");
    passedRow.className = "captcha-passed"; passedRow.hidden = true;
    var passedText = document.createElement("span");
    passedText.textContent = "✓ 验证通过，正在提交…";
    passedRow.appendChild(passedText);
    var alt = document.createElement("div"); alt.className = "captcha-alt";
    var refreshBtn = document.createElement("button");
    refreshBtn.type = "button"; refreshBtn.textContent = "换一题";
    var switchBtn = document.createElement("button");
    switchBtn.type = "button"; switchBtn.textContent = "用算术题验证";
    alt.appendChild(refreshBtn); alt.appendChild(switchBtn);
    box.appendChild(title); box.appendChild(hint);
    box.appendChild(bodyEl); box.appendChild(status);
    box.appendChild(alt);
    box.appendChild(passedRow);
    slot.appendChild(box);

    function setStatus(msg, kind) {
      status.textContent = msg || "";
      status.className = "captcha-status" + (kind ? " " + kind : "");
      status.hidden = !msg;
    }
    function confirmable() {
      if (state.cancelled) return false;
      if (!state.ready || state.verifying || state.passed) return false;
      if (state.kind === "click") return state.clicks.length >= state.needClicks;
      if (state.kind === "math") return state.mathFilled;
      return true;
    }
    function payload() {
      return { challenge_pass: state.pass,
               challenge_id: state.id,
               challenge_answer: state.angle,
               challenge_track: state.track,
               challenge_clicks: state.clicks };
    }
    // Auto-judge shortly after the user lets go / finishes, with
    // a small debounce so nudging or undoing does not burn the
    // one-time challenge.
    function scheduleVerify(delay) {
      if (state.cancelled) return;
      clearTimeout(state.verifyTimer);
      state.verifyTimer = setTimeout(verify, delay || 350);
    }
    function setPassed(on) {
      if (on && state.cancelled) return;
      state.passed = on;
      if (!on) state.pass = "";
      title.hidden = hint.hidden = bodyEl.hidden = on;
      alt.hidden = on;
      passedRow.hidden = !on;
      box.classList.toggle("is-passed", on);
      if (on) {
        setStatus("", "");
        if (onPass) onPass(payload());
      }
    }
    function verify() {
      if (!confirmable()) return;
      state.verifying = true;
      setStatus("正在校验…", "");
      api("/auth/challenge/verify", { body: {
        purpose: purpose, challenge_id: state.id,
        challenge_answer: state.angle,
        challenge_track: state.track,
        challenge_clicks: state.clicks,
      } }).then(function (data) {
        state.verifying = false;
        if (state.cancelled) return;
        if (data.ok && data.challenge_pass) {
          state.pass = data.challenge_pass;
          setPassed(true);
          return;
        }
        if (state.kind === "math" && state.mathInput)
          state.preserveMath = state.mathInput.value;
        setStatus("✗ " + (data.error || "验证没通过") + "，已为你换一题", "bad");
        load(state.kind === "math" ? "math" : "random", true);
      }).catch(function (err) {
        state.verifying = false;
        if (state.cancelled) return;
        if (state.kind === "math" && state.mathInput)
          state.preserveMath = state.mathInput.value;
        setStatus("✗ " + ((err && err.message) || "没校验上") +
          "，已为你换一题", "bad");
        load(state.kind === "math" ? "math" : "random", true);
      });
    }

    function svgImg(svg, altText) {
      var img = document.createElement("img");
      img.alt = altText; img.draggable = false;
      img.src = "data:image/svg+xml;charset=utf-8," +
        encodeURIComponent(svg || "");
      return img;
    }
    function renderRotate(data) {
      title.textContent = "把" + (data.scene || "图片") + "转正";
      hint.textContent = "拖动滑杆或图片，让它正过来，松手自动校验。";
      var stage = document.createElement("div");
      stage.className = "captcha-stage";
      var img = svgImg(data.svg, "倾斜的" + (data.scene || "图片"));
      stage.appendChild(img);
      var row = document.createElement("div"); row.className = "captcha-row";
      var minus = document.createElement("button");
      minus.type = "button"; minus.className = "captcha-nudge";
      minus.textContent = "↺"; minus.setAttribute("aria-label", "逆时针转一点");
      var slider = document.createElement("input");
      slider.type = "range"; slider.min = "0"; slider.max = "359";
      slider.value = "0"; slider.setAttribute("aria-label", "旋转角度");
      var plus = document.createElement("button");
      plus.type = "button"; plus.className = "captcha-nudge";
      plus.textContent = "↻"; plus.setAttribute("aria-label", "顺时针转一点");
      function apply(deg) {
        state.angle = normAngle(deg);
        slider.value = String(Math.round(state.angle));
        img.style.transform = "rotate(" + state.angle + "deg)";
      }
      slider.addEventListener("input", function () { apply(Number(slider.value)); });
      slider.addEventListener("change", function () { scheduleVerify(250); });
      minus.addEventListener("click", function () {
        apply(state.angle - 2); scheduleVerify(800);
      });
      plus.addEventListener("click", function () {
        apply(state.angle + 2); scheduleVerify(800);
      });
      var dragging = null;
      stage.addEventListener("pointerdown", function (ev) {
        dragging = { x: ev.clientX, angle: state.angle };
        stage.setPointerCapture(ev.pointerId);
      });
      stage.addEventListener("pointermove", function (ev) {
        if (dragging) apply(dragging.angle + (ev.clientX - dragging.x) * 0.6);
      });
      stage.addEventListener("pointerup", function () {
        if (dragging) scheduleVerify(250);
        dragging = null;
      });
      stage.addEventListener("pointercancel", function () {
        dragging = null;
        clearTimeout(state.verifyTimer);
      });
      row.appendChild(minus); row.appendChild(slider); row.appendChild(plus);
      bodyEl.appendChild(stage); bodyEl.appendChild(row);
    }
    function renderSlider(data) {
      title.textContent = "把拼块拖进缺口";
      hint.textContent = "按住下方滑杆慢慢拖，松手自动校验；键盘调好后按回车。";
      var stage = document.createElement("div");
      stage.className = "captcha-puzzle";
      var bg = svgImg(data.svg, "带缺口的风景图");
      bg.className = "captcha-puzzle-bg";
      var piece = svgImg(data.piece_svg, "拼块");
      piece.className = "captcha-puzzle-piece";
      stage.appendChild(bg); stage.appendChild(piece);
      var row = document.createElement("div"); row.className = "captcha-row";
      var slider = document.createElement("input");
      slider.type = "range"; slider.min = "0"; slider.max = "272";
      slider.value = "0"; slider.step = "1";
      slider.setAttribute("aria-label", "拖动拼块");
      row.appendChild(slider);
      function place() {
        var w = stage.clientWidth || 320;
        var scale = w / 320;
        piece.style.width = (48 * scale) + "px";
        piece.style.left = (state.angle * scale) + "px";
        piece.style.top = ((data.piece_y - 10) * scale) + "px";
      }
      state.track = [];
      var pointerActive = false, keyboardAdjust = false;
      slider.addEventListener("pointerdown", function () {
        pointerActive = true; keyboardAdjust = false;
        clearTimeout(state.verifyTimer);
        state.dragStart = Date.now();
        state.track = [[0, Number(slider.value)]];
      });
      slider.addEventListener("input", function () {
        state.angle = Number(slider.value);
        if (!state.dragStart) state.dragStart = Date.now();
        state.track.push([Date.now() - state.dragStart, state.angle]);
        place();
        /* 拖动中途不判题（会烧掉一次性题目）：指针拖只等松手；
           键盘调只在回车或停顿很久（长防抖）后才判。 */
        if (!pointerActive) scheduleVerify(3000);
      });
      slider.addEventListener("keydown", function (ev) {
        if (ev.key === "Enter") { ev.preventDefault(); verify(); }
        else keyboardAdjust = true;
      });
      slider.addEventListener("change", function () {
        if (pointerActive) return; /* 松手时 pointerup 判 */
        /* 键盘每按一下方向键也可能触发 change，不能立刻判烧题，
           只走长防抖；回车可立即判。 */
        scheduleVerify(keyboardAdjust ? 3000 : 200);
      });
      slider.addEventListener("blur", function () {
        if (keyboardAdjust && state.track.length) verify();
      });
      slider.addEventListener("pointerup", function () {
        pointerActive = false;
        scheduleVerify(200);
      });
      slider.addEventListener("pointercancel", function () {
        pointerActive = false;
        clearTimeout(state.verifyTimer);
      });
      bodyEl.appendChild(stage); bodyEl.appendChild(row);
      requestAnimationFrame(place);
      window.addEventListener("resize", place);
      state.teardown = function () {
        window.removeEventListener("resize", place);
      };
    }
    function renderClick(data) {
      var names = data.prompt || [];
      state.needClicks = names.length;
      title.textContent = "按顺序点击";
      hint.textContent = "依次点：" + names.join(" → ") +
        "（点错了可以撤销）";
      var stage = document.createElement("div");
      stage.className = "captcha-click";
      var img = svgImg(data.svg, "散布的图标，按提示顺序点击");
      stage.appendChild(img);
      var row = document.createElement("div"); row.className = "captcha-row";
      var status = document.createElement("span");
      status.className = "captcha-click-status";
      var undo = document.createElement("button");
      undo.type = "button"; undo.className = "captcha-nudge captcha-undo";
      undo.textContent = "撤销";
      row.appendChild(status); row.appendChild(undo);
      state.clicks = [];
      function redraw() {
        stage.querySelectorAll(".captcha-dot").forEach(function (d) {
          d.remove();
        });
        state.clicks.forEach(function (c, i) {
          var dot = document.createElement("span");
          dot.className = "captcha-dot";
          dot.textContent = String(i + 1);
          dot.style.left = (c[0] / 320 * 100) + "%";
          dot.style.top = (c[1] / 190 * 100) + "%";
          stage.appendChild(dot);
        });
        status.textContent = state.clicks.length >= names.length
          ? "点完了，正在校验…"
          : "已点 " + state.clicks.length + " / " + names.length +
            "，下一个：" + (names[state.clicks.length] || "");
        }
      stage.addEventListener("click", function (ev) {
        if (state.clicks.length >= names.length) return;
        var r = stage.getBoundingClientRect();
        var x = (ev.clientX - r.left) / r.width * 320;
        var y = (ev.clientY - r.top) / r.height * 190;
        state.clicks.push([Math.round(x), Math.round(y)]);
        redraw();
        if (state.clicks.length >= names.length) scheduleVerify(450);
      });
      undo.addEventListener("click", function () {
        clearTimeout(state.verifyTimer);
        state.clicks.pop(); redraw();
      });
      bodyEl.appendChild(stage); bodyEl.appendChild(row);
      redraw();
    }
    function load(kind, keepStatus) {
      if (state.cancelled) return;
      /* 请求序号：只采纳最后一次 load 的响应，旧响应不覆盖新题 */
      var seq = ++state.loadSeq;
      if (state.teardown) { state.teardown(); state.teardown = null; }
      clearTimeout(state.verifyTimer);
      state.mathInput = null;
      state.ready = false; state.kind = kind; state.angle = 0;
      state.track = []; state.clicks = []; state.dragStart = 0;
      state.needClicks = 0; state.mathFilled = false;
      switchBtn.textContent = kind === "math" ? "用图片验证" : "用算术题验证";
      bodyEl.textContent = "加载验证中…";
      if (!keepStatus) setStatus("加载验证中…", "");
      api("/auth/challenge", { body: { purpose: purpose, kind: kind } })
        .then(function (data) {
          if (state.cancelled || seq !== state.loadSeq) return;
          if (!data.ok) {
            bodyEl.textContent = "";
            setStatus("✗ " + (data.error || "验证加载失败") + "，点换一题重试", "bad");
            return;
          }
          state.id = data.challenge_id; state.ready = true;
          state.kind = data.kind;
          bodyEl.textContent = "";
          if (data.kind === "math") {
            title.textContent = "算一算";
            hint.textContent = "答对这道题，证明你不是机器人。填好后按回车或点别处校验。";
            var wrap = document.createElement("div");
            wrap.className = "captcha-math";
            /* 服务端只回 svg（七段笔画），不回题目明文 */
            var q = svgImg(data.svg, "算术题");
            q.className = "captcha-math-img";
            var input = document.createElement("input");
            input.type = "number"; input.inputMode = "numeric";
            input.setAttribute("aria-label", "算术题答案");
            state.mathInput = input;
            if (state.preserveMath) {
              /* 上一题没过换了新题：已填的数字保留，改完再判 */
              input.value = state.preserveMath;
              state.preserveMath = "";
              state.angle = Number(input.value);
              state.mathFilled = input.value.trim() !== "";
            }
            input.addEventListener("input", function () {
              state.angle = Number(input.value);
              state.mathFilled = input.value.trim() !== "";
              /* 输入中途不判题，免得没填完就烧掉题目 */
              clearTimeout(state.verifyTimer);
            });
            input.addEventListener("keydown", function (ev) {
              if (ev.key === "Enter") { ev.preventDefault(); verify(); }
            });
            input.addEventListener("blur", function (ev) {
              var to = ev.relatedTarget;
              if (to && to.closest &&
                  to.closest(".captcha-alt, .captcha-cancel")) return;
              if (state.mathFilled) verify();
            });
            wrap.appendChild(q); wrap.appendChild(input);
            bodyEl.appendChild(wrap);
          } else if (data.kind === "slider") renderSlider(data);
          else if (data.kind === "click") renderClick(data);
          else renderRotate(data);
          if (!keepStatus) setStatus("", "");
            })
        .catch(function (err) {
          if (state.cancelled || seq !== state.loadSeq) return;
          bodyEl.textContent = "";
          setStatus("✗ " + ((err && err.message) || "验证没加载出来") +
            "，点换一题重试", "bad");
        });
    }
    refreshBtn.addEventListener("click", function () {
      load(state.kind === "math" ? "math" : "random");
    });
    switchBtn.addEventListener("click", function () {
      load(state.kind === "math" ? "random" : "math");
    });
    if (notice) setStatus(notice, notice.charAt(0) === "✗" ? "bad" : "");
    load("random", !!notice);
    return {
      payload: payload,
      refresh: function () {
        if (state.cancelled) return;
        setPassed(false);
        load(state.kind === "math" ? "math" : "random");
      },
      destroy: function () {
        state.cancelled = true;
        state.loadSeq++;
        clearTimeout(state.verifyTimer);
        if (state.teardown) { state.teardown(); state.teardown = null; }
      },
      ready: function () { return state.ready; },
      passed: function () { return state.passed; },
    };
  }


  /* ---------- 人机验证：Turnstile 优先，加载失败切自建 ----------
     页面上不摆验证组件：点提交后才在弹层里触发。Turnstile
     用 execute 模式（interaction-only，尽量无感），拿到 token
     回调 onPass 自动继续提交；脚本加载失败/超时（国内网络
     慢或被拦）6 秒后自动切自建三合一，不卡注册。 */
  var TURNSTILE_SITEKEY = "0x4AAAAAAHLcbDF3IRQCaWOM";
  var turnstileLoading = null;
  function loadTurnstile() {
    if (window.turnstile) return Promise.resolve(window.turnstile);
    if (turnstileLoading) return turnstileLoading;
    turnstileLoading = new Promise(function (resolve, reject) {
      var done = false;
      var timer = setTimeout(function () {
        if (!done) { done = true; reject(new Error("timeout")); }
      }, 6000);
      var script = document.createElement("script");
      script.src = "https://challenges.cloudflare.com/turnstile/v0/api.js?render=explicit";
      script.async = true;
      script.addEventListener("load", function () {
        if (done) return;
        done = true; clearTimeout(timer);
        if (window.turnstile) resolve(window.turnstile);
        else reject(new Error("no turnstile"));
      });
      script.addEventListener("error", function () {
        if (done) return;
        done = true; clearTimeout(timer);
        reject(new Error("load failed"));
      });
      document.head.appendChild(script);
    });
    // A failed load may succeed on a later panel; do not cache it.
    turnstileLoading.catch(function () { turnstileLoading = null; });
    return turnstileLoading;
  }
  function makeCaptcha(slot, purpose, onPass, forceSelf) {
    var mode = "turnstile", token = "", widgetId = null, self = null;
    var passed = false, cancelled = false;
    slot.hidden = false;
    slot.textContent = "";
    var box = document.createElement("div"); box.className = "captcha";
    // No inner title: the modal heading already says 人机验证
    // (the self-hosted check keeps its own task prompt instead).
    var hint = document.createElement("p"); hint.className = "captcha-hint";
    hint.textContent = "完成下方验证，证明你不是机器人。";
    var holder = document.createElement("div");
    holder.className = "turnstile-box";
    holder.textContent = "正在验证…";
    var status = document.createElement("p");
    status.className = "captcha-status";
    status.setAttribute("aria-live", "polite");
    status.hidden = true;
    var passedRow = document.createElement("div");
    passedRow.className = "captcha-passed"; passedRow.hidden = true;
    var passedText = document.createElement("span");
    passedText.textContent = "✓ 验证通过，正在提交…";
    passedRow.appendChild(passedText);
    var alt = document.createElement("div"); alt.className = "captcha-alt";
    var switchBtn = document.createElement("button");
    switchBtn.type = "button"; switchBtn.textContent = "验证加载不出来？换一种验证";
    alt.appendChild(switchBtn);
    box.appendChild(hint);
    box.appendChild(holder); box.appendChild(status);
    box.appendChild(alt); box.appendChild(passedRow);
    slot.appendChild(box);

    function setStatus(msg, kind) {
      status.textContent = msg || "";
      status.className = "captcha-status" + (kind ? " " + kind : "");
      status.hidden = !msg;
    }
    var watchdog = null, retries = 0;
    function armWatchdog(ms) {
      clearTimeout(watchdog);
      watchdog = setTimeout(function () {
        // No callback at all (script loaded but the widget
        // stalled): switch instead of spinning forever.
        if (mode === "turnstile" && !passed)
          fallback("✗ 验证一直没响应，已为你换一种验证");
      }, ms);
    }
    function setPassed(on) {
      if (on && cancelled) return;
      passed = on;
      if (!on) token = "";
      hint.hidden = holder.hidden = on;
      alt.hidden = on;
      passedRow.hidden = !on;
      box.classList.toggle("is-passed", on);
      if (on) {
        clearTimeout(watchdog);
        setStatus("", "");
        if (onPass) onPass({ turnstile_token: token });
      }
    }
    function fallback(notice) {
      if (cancelled || mode === "self") return;
      mode = "self"; token = ""; passed = false;
      clearTimeout(watchdog);
      if (widgetId !== null && window.turnstile) {
        try { window.turnstile.remove(widgetId); } catch (e) {}
        widgetId = null;
      }
      self = makeSelfCaptcha(slot, purpose, function (payload) {
        if (!cancelled && onPass) onPass(payload);
      }, notice || "");
    }
    function resetWidget() {
      token = "";
      passed = false;
      hint.hidden = holder.hidden = false;
      setStatus("", "");
      alt.hidden = false;
      passedRow.hidden = true;
      box.classList.remove("is-passed");
      if (widgetId !== null && window.turnstile) {
        try {
          window.turnstile.reset(widgetId);
          window.turnstile.execute(widgetId);
          armWatchdog(15000);
        } catch (e) { fallback("✗ 验证组件出错，已为你换一种验证"); }
      }
    }
    // Expired/timeout may retry once; a second one means this
    // widget will not complete here, so switch instead of
    // looping reset+execute forever.
    function retryOrFallback(msg) {
      if (cancelled || mode !== "turnstile" || passed) return;
      retries++;
      if (retries > 1) { fallback(msg + "，已为你换一种验证"); return; }
      resetWidget();
      setStatus(msg + "，正在重新验证…", "bad");
    }
    switchBtn.addEventListener("click", function () {
      fallback("已换一种验证，完成下方题目即可。");
    });
    function startTurnstile() {
      loadTurnstile().then(function (turnstile) {
        if (cancelled || mode !== "turnstile") return;
        holder.textContent = "";
        try {
          widgetId = turnstile.render(holder, {
            sitekey: TURNSTILE_SITEKEY,
            action: purpose,
            execution: "execute",
            appearance: "interaction-only",
            theme: root.getAttribute("data-theme") === "dark"
              ? "dark" : "light",
            language: "zh-CN",
            callback: function (t) {
              if (cancelled || mode !== "turnstile" || passed) return;
              token = t; setPassed(true);
            },
            "before-interactive-callback": function () {
              // User is being asked to interact: give them time.
              armWatchdog(90000);
              setStatus("请完成上方验证，通过后会自动提交", "");
            },
            "after-interactive-callback": function () {
              armWatchdog(15000);
            },
            "expired-callback": function () {
              retryOrFallback("✗ 验证过期了");
            },
            "error-callback": function () {
              if (!cancelled)
                fallback("✗ 验证组件出错，已为你换一种验证");
              return true;
            },
            "timeout-callback": function () {
              retryOrFallback("✗ 验证超时了");
            },
          });
          turnstile.execute(widgetId);
          armWatchdog(15000);
        } catch (e) { fallback("✗ 验证组件出错，已为你换一种验证"); }
      }).catch(function () {
        fallback("✗ 验证组件没加载出来，已为你换一种验证");
      });
    }
    /* forceSelf 时直接用自建验证，连 Turnstile 脚本都不加载 */
    if (forceSelf) fallback("");
    else {
      // Ask the server which check to open with first: if its
      // Turnstile configuration is broken, opening Turnstile
      // would pass here and then bounce into a second modal.
      api("/auth/human-method", { method: "GET", timeoutMs: 3000 })
        .then(function (data) {
          if (cancelled || mode !== "turnstile") return;
          if (data && data.method === "self")
            fallback("✗ 人机验证服务配置有问题，已为你切换另一种验证");
          else startTurnstile();
        })
        .catch(function () {
          if (!cancelled && mode === "turnstile") startTurnstile();
        });
    }
    return {
      payload: function () {
        return mode === "self"
          ? self.payload() : { turnstile_token: token };
      },
      refresh: function () {
        if (cancelled) return;
        retries = 0;
        if (mode === "self") self.refresh();
        else resetWidget();
      },
      destroy: function () {
        cancelled = true;
        clearTimeout(watchdog);
        if (self) self.destroy();
        if (widgetId !== null && window.turnstile) {
          try { window.turnstile.remove(widgetId); } catch (e) {}
          widgetId = null;
        }
      },
      fallback: fallback,
      ready: function () {
        return mode === "self" ? self.ready() : widgetId !== null;
      },
      passed: function () {
        return mode === "self" ? self.passed() : passed;
      },
    };
  }

  /* ---------- 验证弹层：点提交后才出现，通过自动提交 ----------
     每轮一个 token：取消后旧轮的异步结果（Turnstile 回调、
     自建校验、延时关闭）只能关自己那轮，关不掉新弹层。 */
  var captchaOverlay = null, captchaResolve = null, captchaWidget = null;
  var captchaReturnFocus = null, captchaRound = 0, captchaInerted = [];
  function setBackgroundInert(overlay, on) {
    if (on) {
      captchaInerted = [];
      Array.prototype.forEach.call(document.body.children, function (el) {
        if (el === overlay || el.tagName === "SCRIPT") return;
        captchaInerted.push({ el: el, was: !!el.inert });
        el.inert = true;
      });
    } else {
      captchaInerted.forEach(function (item) { item.el.inert = item.was; });
      captchaInerted = [];
    }
  }
  function closeCaptcha(payload, round) {
    if (!captchaOverlay) return;
    if (round !== undefined && round !== captchaRound) return;
    var resolve = captchaResolve;
    captchaResolve = null;
    if (captchaWidget) { captchaWidget.destroy(); captchaWidget = null; }
    setBackgroundInert(captchaOverlay, false);
    captchaOverlay.remove();
    captchaOverlay = null;
    document.removeEventListener("keydown", captchaKeys, true);
    if (captchaReturnFocus && captchaReturnFocus.focus)
      captchaReturnFocus.focus();
    captchaReturnFocus = null;
    if (resolve) resolve(payload || null);
  }
  function captchaKeys(ev) {
    if (!captchaOverlay) return;
    var round = captchaRound;
    if (ev.key === "Escape") {
      ev.preventDefault(); closeCaptcha(null, round); return;
    }
    if (ev.key !== "Tab") return;
    /* 焦点陷阱含 iframe（Turnstile）和弹层容器本身 */
    var focusables = captchaOverlay.querySelectorAll(
      "button, input, iframe, a[href], [tabindex]");
    var list = Array.prototype.filter.call(focusables, function (el) {
      return !el.disabled && el.offsetParent !== null &&
        el.getAttribute("tabindex") !== "-1";
    });
    if (!list.length) { ev.preventDefault(); return; }
    var first = list[0], last = list[list.length - 1];
    var active = document.activeElement;
    var inside = captchaOverlay.contains(active);
    var dialogEl = captchaOverlay.querySelector(".captcha-dialog");
    if (ev.shiftKey && (!inside || active === first || active === dialogEl)) {
      ev.preventDefault(); last.focus();
    } else if (!ev.shiftKey && (!inside || active === last)) {
      ev.preventDefault(); first.focus();
    }
  }
  // Opens the verification modal; resolves with the proof payload
  // on pass (after a brief "✓ 验证通过" beat), or null on cancel.
  function openCaptcha(purpose, opts) {
    opts = opts || {};
    if (captchaOverlay) closeCaptcha(null);
    var round = ++captchaRound;
    captchaReturnFocus = document.activeElement;
    return new Promise(function (resolve) {
      captchaResolve = resolve;
      var overlay = document.createElement("div");
      overlay.className = "captcha-overlay";
      var dialog = document.createElement("div");
      dialog.className = "captcha-dialog";
      dialog.setAttribute("role", "dialog");
      dialog.setAttribute("aria-modal", "true");
      dialog.setAttribute("aria-label", "人机验证");
      dialog.tabIndex = -1;
      var head = document.createElement("div");
      head.className = "captcha-dialog-head";
      var heading = document.createElement("h2");
      heading.textContent = "人机验证";
      var cancelBtn = document.createElement("button");
      cancelBtn.type = "button";
      cancelBtn.className = "captcha-cancel";
      cancelBtn.textContent = "取消";
      cancelBtn.setAttribute("aria-label", "取消验证，回到表单");
      head.appendChild(heading); head.appendChild(cancelBtn);
      var note = document.createElement("p");
      note.className = "captcha-dialog-note";
      note.textContent = opts.message ||
        "验证通过后会自动继续提交，不用再点按钮。";
      var slot = document.createElement("div");
      dialog.appendChild(head); dialog.appendChild(note);
      dialog.appendChild(slot);
      overlay.appendChild(dialog);
      document.body.appendChild(overlay);
      captchaOverlay = overlay;
      setBackgroundInert(overlay, true);
      cancelBtn.addEventListener("click", function () {
        closeCaptcha(null, round);
      });
      overlay.addEventListener("pointerdown", function (ev) {
        if (ev.target === overlay) closeCaptcha(null, round);
      });
      document.addEventListener("keydown", captchaKeys, true);
      captchaWidget = makeCaptcha(slot, purpose, function (payload) {
        if (round !== captchaRound) return;
        // Let the "✓ 验证通过，正在提交…" state register, then
        // close and hand the proof back for auto-submit.
        setTimeout(function () { closeCaptcha(payload, round); }, 450);
      }, !!opts.forceSelf);
      /* 初始焦点给容器，读屏先报弹层，Tab 再进取消/验证控件 */
      dialog.focus();
    });
  }

  /* ---------- 视图切换 ---------- */
  function showPanel(name) {
    ["panelLogin", "panelRegister", "panelReset"].forEach(function (id) {
      $(id).hidden = id !== name;
    });
    var isLogin = name === "panelLogin", isReg = name === "panelRegister";
    $("tabLogin").setAttribute("aria-selected", String(isLogin));
    $("tabRegister").setAttribute("aria-selected", String(isReg));
    $("tabLogin").tabIndex = isLogin ? 0 : -1;
    $("tabRegister").tabIndex = isReg ? 0 : -1;
  }
  $("tabLogin").addEventListener("click", function () { showPanel("panelLogin"); });
  $("tabRegister").addEventListener("click", function () { showPanel("panelRegister"); });
  /* tablist 键盘：左右方向键在两标签间移动并切换，Home/End 到两端 */
  document.querySelector(".tabs").addEventListener("keydown", function (ev) {
    var tabs = [$("tabLogin"), $("tabRegister")];
    var idx = tabs.indexOf(document.activeElement);
    if (idx < 0) return;
    var next = null;
    if (ev.key === "ArrowRight" || ev.key === "ArrowDown")
      next = tabs[(idx + 1) % tabs.length];
    else if (ev.key === "ArrowLeft" || ev.key === "ArrowUp")
      next = tabs[(idx + tabs.length - 1) % tabs.length];
    else if (ev.key === "Home") next = tabs[0];
    else if (ev.key === "End") next = tabs[tabs.length - 1];
    if (!next) return;
    ev.preventDefault();
    showPanel(next === tabs[0] ? "panelLogin" : "panelRegister");
    next.focus();
  });
  function carryEmail(fromId, toId) {
    var v = $(fromId).email.value.trim();
    if (v && !$(toId).email.value) $(toId).email.value = v;
  }
  $("toReset").addEventListener("click", function () {
    carryEmail("panelLogin", "panelReset");
    showPanel("panelReset");
    $("panelReset").recovery_code.focus();
  });
  $("toLogin").addEventListener("click", function () {
    carryEmail("panelReset", "panelLogin");
    showPanel("panelLogin");
    $("panelLogin").password.focus();
  });
  /* Caps Lock 提示（大厂标配）：密码框按键时检测 */
  document.querySelectorAll('input[type="password"]').forEach(function (input) {
    input.addEventListener("keyup", function (ev) {
      if (!ev.getModifierState) return;
      var on = ev.getModifierState("CapsLock");
      var msg = input.closest(".field").querySelector(".field-msg");
      if (on) { msg.textContent = "大写锁定（Caps Lock）开着"; msg.className = "field-msg caps-hint"; }
      else if (msg.classList.contains("caps-hint")) { msg.textContent = ""; msg.className = "field-msg"; }
    });
  });

  /* ---------- 字段实时校验 ---------- */
  document.querySelectorAll('input[type="email"]').forEach(function (input) {
    input.addEventListener("blur", function () {
      if (input.value && !emailOk(input.value.trim()))
        fieldMsg(input, "邮箱格式看起来不对", "bad");
      else fieldMsg(input, "", "");
    });
  });
  document.querySelectorAll(".pw-toggle").forEach(function (btn) {
    btn.addEventListener("click", function () {
      var input = btn.parentElement.querySelector("input");
      var show = input.type === "password";
      input.type = show ? "text" : "password";
      btn.textContent = show ? "隐藏" : "显示";
      btn.setAttribute("aria-label", show ? "隐藏密码" : "显示密码");
      input.focus();
    });
  });
  ["panelRegister", "panelReset"].forEach(function (formId) {
    var form = $(formId);
    var pw = form.querySelector('input[name="password"], input[name="new_password"]');
    var bar = form.querySelector(".strength");
    pw.addEventListener("input", function () {
      bar.setAttribute("data-level", String(passwordLevel(pw.value)));
      var err = pw.value ? passwordError(pw.value, form.email.value.trim()) : "";
      fieldMsg(pw, err || (pw.value ? "这个密码可以" : "至少 10 位，字母、数字、符号至少混两种"),
               err ? "bad" : "good");
    });
  });
  var regPw2 = $("panelRegister").password2;
  function checkPw2() {
    var same = regPw2.value === $("panelRegister").password.value;
    fieldMsg(regPw2, regPw2.value && !same ? "两次密码不一样" : "",
             regPw2.value && !same ? "bad" : "");
  }
  regPw2.addEventListener("input", checkPw2);
  /* 双向：改第一个密码时，已填的确认密码也要重新对一遍 */
  $("panelRegister").password.addEventListener("input", checkPw2);

  /* ---------- 账号展示 ---------- */
  function fmtDate(ms) {
    return ms ? new Date(ms).toLocaleDateString("zh-CN") : "—";
  }
  var meData = null;
  function renderProfile(user) {
    var username = user.username || "";
    $("meUsername").textContent = username || user.email;
    $("meEmail").textContent = user.email;
    var avatar = $("meAvatar");
    if (user.avatar) {
      avatar.classList.add("has-image");
      avatar.style.backgroundImage = "url(" + user.avatar + ")";
      avatar.textContent = "";
    } else {
      avatar.classList.remove("has-image");
      avatar.style.backgroundImage = "";
      avatar.textContent = avatarInitial(username);
    }
    $("profileForm").username.value = username;
    $("avatarClear").hidden = !user.avatar;
  }
  function showMe(data) {
    meData = data;
    $("authView").hidden = true;
    $("recoveryView").hidden = true;
    $("meView").hidden = false;
    renderProfile(data.user);
    $("meMeta").textContent = "注册于 " + fmtDate(data.user.created_ms) +
      (data.user.banned ? " · 账号已被封禁" : "");
    var ent = data.entitlement || {};
    $("meEntitlement").textContent = ent.permanent
      ? "永久权益"
      : ent.entitled
        ? "权益有效至 " + fmtDate(ent.expires_ms)
        : "暂无激活权益，在软件里输入激活码后绑定账号即可跨设备使用";
    var devices = data.devices || [];
    $("meDeviceCount").textContent =
      "（" + devices.length + " / " + (data.device_limit || 3) + "）";
    var list = $("meDevices");
    list.textContent = "";
    if (!devices.length) {
      var li = document.createElement("li");
      li.textContent = "还没有绑定设备，在软件里登录账号会自动绑定";
      list.appendChild(li);
    }
    devices.forEach(function (d) {
      var li = document.createElement("li");
      var code = document.createElement("span"); code.textContent = d.device_code;
      var time = document.createElement("time");
      time.textContent = "最近 " + fmtDate(d.last_ms);
      var unbind = document.createElement("button");
      unbind.type = "button"; unbind.className = "unbind-btn";
      unbind.textContent = "解绑";
      unbind.setAttribute("aria-label", "解绑设备 " + d.device_code);
      unbind.addEventListener("click", function () {
        unbind.disabled = true;
        api("/auth/unbind-device", { auth: true,
          body: { device_code: d.device_code } })
          .then(function (res) {
            if (res.ok) refreshMe();
            else { unbind.disabled = false;
              showError($("meView"), res.error || "解绑失败，请重试"); }
          })
          .catch(function (err) { unbind.disabled = false;
            showError($("meView"), err.message); });
      });
      li.appendChild(code); li.appendChild(time); li.appendChild(unbind);
      list.appendChild(li);
    });
    loadHistory();
    renderDeletion(data);
  }
  function refreshMe() {
    api("/auth/me", { method: "GET", auth: true })
      .then(function (data) { if (data.ok) showMe(data); })
      .catch(function () {});
  }
  /* 登录记录与软件同一接口：异地标记逐条上屏，文字全走
     textContent。 */
  function loadHistory() {
    var list = $("meHistory");
    if (!list) return;
    api("/auth/login-history", { method: "GET", auth: true })
      .then(function (data) {
        list.textContent = "";
        var rows = (data && data.login_history) || [];
        if (!rows.length) {
          var li = document.createElement("li");
          li.textContent = "暂无登录记录";
          list.appendChild(li);
          return;
        }
        rows.slice(0, 10).forEach(function (r) {
          var li = document.createElement("li");
          if (r.foreign) li.className = "foreign";
          var place = [r.country, r.region, r.city]
            .filter(Boolean).join(" ") || "地点未知";
          var main = document.createElement("span");
          main.textContent = place + " · " +
            (r.device_code || "官网登录") + (r.foreign ? " · 异地" : "");
          var time = document.createElement("time");
          time.textContent = r.at_ms
            ? new Date(r.at_ms).toLocaleString("zh-CN") : "";
          li.appendChild(main); li.appendChild(time);
          list.appendChild(li);
        });
      })
      .catch(function () {});
  }
  var recoveryCodeValue = "", recoveryThenData = null;
  function showRecovery(code, thenData) {
    recoveryCodeValue = code;
    recoveryThenData = thenData;
    $("authView").hidden = true;
    $("meView").hidden = true;
    $("recoveryView").hidden = false;
    $("recoveryCode").textContent = code;
    $("recoverySaved").checked = false;
    $("recoveryDone").disabled = true;
    $("copyRecovery").textContent = "复制恢复码";
  }
  $("recoverySaved").addEventListener("change", function () {
    $("recoveryDone").disabled = !$("recoverySaved").checked;
  });
  $("copyRecovery").addEventListener("click", function () {
    var btn = $("copyRecovery");
    var fail = function () {
      btn.textContent = "复制失败，请手动抄下上面的恢复码";
    };
    if (navigator.clipboard && navigator.clipboard.writeText) {
      navigator.clipboard.writeText(recoveryCodeValue).then(function () {
        btn.textContent = "已复制";
      }, fail);
    } else fail();
  });
  $("recoveryDone").addEventListener("click", function () {
    if (recoveryThenData) showMe(recoveryThenData);
    else {
      $("recoveryView").hidden = true;
      $("authView").hidden = false;
      showPanel("panelLogin");
    }
  });

  /* ---------- 提交：先校验表单，再弹验证，通过自动提交 ---------- */
  // Login only needs verification after repeated failures: the
  // first attempt goes straight through, and once the server
  // says captcha_required the next click verifies first.
  /* 锁定倒计时：按钮禁用并逐秒显示剩余，结束自动恢复 */
  function startLockCountdown(form, btn, label, sec) {
    var left = Math.max(1, Math.round(sec));
    btn.disabled = true;
    (function tick() {
      if (left <= 0) {
        btn.disabled = false;
        btn.textContent = label;
        showError(form, "");
        return;
      }
      btn.textContent = "请 " + left + " 秒后再试";
      var wait = left >= 60
        ? Math.floor(left / 60) + " 分 " + (left % 60) + " 秒" : left + " 秒";
      showError(form, "登录失败次数太多，账号暂时锁定，" + wait +
        "后可重试；不想等就点「忘记密码」用恢复码重置密码，重置后立即解锁");
      left -= 1;
      setTimeout(tick, 1000);
    })();
  }
  function submit(formId, purpose, build, onOk) {
    var form = $(formId);
    var captchaPurpose = purpose === "reset-password" ? "reset" : purpose;
    var inFlight = false;
    form.addEventListener("submit", function (ev) {
      ev.preventDefault();
      if (inFlight) return;
      showError(form, "");
      var body = build(form);
      if (!body) return; // field errors first; no captcha popup
      body.hp_field = form.hp_field.value;
      var btn = form.querySelector('button[type="submit"]');
      var label = btn.textContent;
      inFlight = true;
      busy(btn, true, label);
      // One verification round per submit. The only exception is
      // the server reporting its Turnstile side is unavailable
      // (captcha_fallback) before the self-hosted check has run:
      // switch once. Any other captcha rejection is shown as a
      // form error instead of popping another modal — re-popping
      // looped users through repeated verifications.
      var usedSelf = false, fellBack = false;
      function finish() {
        inFlight = false;
        busy(btn, false, label);
      }
      function send() {
        // Register/reset do a siteverify call plus password
        // hashing server-side; give them more room than a plain
        // read so a slow mobile network does not abort a request
        // that would have succeeded.
        api("/auth/" + purpose, { body: body, timeoutMs: 30000 })
          .then(function (data) {
          if (data.ok) { finish(); onOk(data); return; }
          if (purpose === "login" && data.captcha_required &&
              !body.turnstile_token && !body.challenge_pass) {
            // Risk-based step-up: the server wants a human check
            // for THIS attempt (repeated failures). Pop it now
            // and auto-resubmit on pass. The old code only set a
            // flag for the next click and, because the server
            // also sends captcha:true, never even set it — users
            // with the right password just saw an error.
            openCaptcha("login", {
              message: "为了确认是你本人，请完成一次人机验证，通过后会自动登录。",
            }).then(function (payload) {
              if (!payload) {
                finish();
                showError(form, "需要先完成人机验证才能继续登录");
                return;
              }
              if (payload.challenge_pass) usedSelf = true;
              Object.assign(body, payload);
              send();
            });
            return;
          }
          if (data.retry_after_sec) {
            startLockCountdown(form, btn, label, data.retry_after_sec);
          }
          if (data.captcha_fallback && !usedSelf && !fellBack) {
            fellBack = true;
            delete body.turnstile_token;
            delete body.challenge_pass;
            openCaptcha(captchaPurpose, {
              forceSelf: true,
              message: data.error
                ? data.error + "，验证通过后会自动继续提交。"
                : undefined,
            }).then(function (payload) {
              if (!payload) { finish(); return; }
              usedSelf = true;
              Object.assign(body, payload);
              send();
            });
            return;
          }
          finish();
          showError(form, data.error || "出了点问题，请重试");
        }).catch(function (err) {
          finish();
          var msg = (err && err.message) || "出了点问题，请重试";
          // A timeout is ambiguous: the server may have finished
          // anyway. Point at login instead of a blind re-register
          // (which would then say the email is taken).
          if (err && err.kind === "timeout" && purpose === "register")
            msg += "。如果刚才其实注册成功了，直接登录试试";
          showError(form, msg);
        });
      }
      var needFirst = purpose !== "login";
      if (!needFirst) { send(); return; }
      openCaptcha(captchaPurpose).then(function (payload) {
        if (!payload) { finish(); return; }
        if (payload.challenge_pass) usedSelf = true;
        Object.assign(body, payload);
        send();
      });
    });
  }
  submit("panelLogin", "login", function (form) {
    var email = form.email.value.trim();
    if (!emailOk(email)) { fieldMsg(form.email, "邮箱格式看起来不对", "bad"); return null; }
    if (!form.password.value) { fieldMsg(form.password, "请输入密码", "bad"); return null; }
    return { email: email, password: form.password.value,
             remember: !!form.remember.checked };
  }, function (data) {
    setToken(data.token, $("panelLogin").remember.checked);
    var next = nextPath();
    if (next) { location.href = next; return; }
    showMe(data);
  });

  submit("panelRegister", "register", function (form) {
    var email = form.email.value.trim();
    if (!emailOk(email)) { fieldMsg(form.email, "邮箱格式看起来不对", "bad"); return null; }
    var err = passwordError(form.password.value, email);
    if (err) { fieldMsg(form.password, err, "bad"); return null; }
    if (form.password.value !== form.password2.value) {
      fieldMsg(form.password2, "两次密码不一样", "bad"); return null;
    }
    return { email: email, password: form.password.value };
  }, function (data) {
    setToken(data.token, true);
    showRecovery(data.recovery_code, data);
  });

  submit("panelReset", "reset-password", function (form) {
    var email = form.email.value.trim();
    if (!emailOk(email)) { fieldMsg(form.email, "邮箱格式看起来不对", "bad"); return null; }
    if (!form.recovery_code.value.trim()) {
      fieldMsg(form.recovery_code, "请输入恢复码", "bad"); return null;
    }
    var err = passwordError(form.new_password.value, email);
    if (err) { fieldMsg(form.new_password, err, "bad"); return null; }
    return { email: email,
             recovery_code: form.recovery_code.value.trim().toUpperCase(),
             new_password: form.new_password.value };
  }, function (data) { showRecovery(data.recovery_code, null); });

  /* ---------- 资料：用户名/头像 ---------- */
  function formOk(form, msg) {
    var el = form.querySelector(".form-ok");
    if (el) { el.textContent = msg || ""; el.hidden = !msg; }
  }
  function saveProfile(body, form) {
    showError(form, ""); formOk(form, "");
    return api("/auth/profile", { auth: true, body: body, timeoutMs: 30000 })
      .then(function (data) {
        if (!data.ok) { showError(form, data.error || "保存失败，请重试"); return null; }
        meData = data;
        renderProfile(data.user);
        formOk(form, "资料已保存，软件里同步显示");
        return data;
      })
      .catch(function (err) {
        showError(form, (err && err.message) || "保存失败，请重试");
        return null;
      });
  }
  $("profileForm").addEventListener("submit", function (ev) {
    ev.preventDefault();
    var form = $("profileForm");
    var name = form.username.value.trim();
    var err = usernameError(name);
    if (err) { fieldMsg(form.username, err, "bad"); return; }
    fieldMsg(form.username, "", "");
    var btn = $("profileSave");
    busy(btn, true, "保存用户名");
    saveProfile({ username: name }, form).then(function () {
      busy(btn, false, "保存用户名");
    });
  });
  /* 头像：浏览器里居中裁方 + 缩到 256px 再传（服务端上限
     128KB）；PNG 超限自动换 JPEG。 */
  $("avatarFile").addEventListener("change", function () {
    var input = $("avatarFile");
    var file = input.files && input.files[0];
    input.value = "";
    if (!file) return;
    var form = $("profileForm");
    if (!/^image\/(png|jpeg|webp)$/.test(file.type)) {
      showError(form, "头像只支持 png/jpeg/webp 图片");
      return;
    }
    if (file.size > 16 * 1024 * 1024) {
      showError(form, "头像文件太大了，换一张 16MB 以内的图片");
      return;
    }
    var url = URL.createObjectURL(file);
    var img = new Image();
    img.onload = function () {
      URL.revokeObjectURL(url);
      var side = Math.min(img.naturalWidth, img.naturalHeight);
      if (!side) { showError(form, "这张图读不出来，换一张"); return; }
      var canvas = document.createElement("canvas");
      canvas.width = 256; canvas.height = 256;
      var ctx = canvas.getContext("2d");
      ctx.drawImage(img,
        (img.naturalWidth - side) / 2, (img.naturalHeight - side) / 2,
        side, side, 0, 0, 256, 256);
      var dataUrl = canvas.toDataURL("image/png");
      if (dataUrl.length > 170000)
        dataUrl = canvas.toDataURL("image/jpeg", 0.85);
      saveProfile({ avatar: dataUrl }, form);
    };
    img.onerror = function () {
      URL.revokeObjectURL(url);
      showError(form, "这张图读不出来，换一张 png/jpeg/webp");
    };
    img.src = url;
  });
  $("avatarClear").addEventListener("click", function () {
    saveProfile({ avatar: "" }, $("profileForm"));
  });

  /* ---------- 修改密码（验旧密码；勾选其他设备下线） ---------- */
  $("changePasswordForm").addEventListener("submit", function (ev) {
    ev.preventDefault();
    var form = $("changePasswordForm");
    showError(form, ""); formOk(form, "");
    if (!form.old_password.value) {
      fieldMsg(form.old_password, "请输入旧密码", "bad"); return;
    }
    var err = passwordError(form.new_password.value,
      meData && meData.user ? meData.user.email : "");
    if (err) { fieldMsg(form.new_password, err, "bad"); return; }
    var btn = form.querySelector('button[type="submit"]');
    busy(btn, true, "修改密码");
    api("/auth/change-password", { auth: true, timeoutMs: 30000, body: {
      old_password: form.old_password.value,
      new_password: form.new_password.value,
      logout_others: !!form.logout_others.checked
    } }).then(function (data) {
      busy(btn, false, "修改密码");
      if (!data.ok) { showError(form, data.error || "修改失败，请重试"); return; }
      form.old_password.value = "";
      form.new_password.value = "";
      formOk(form, data.logout_others
        ? "密码已修改，其他设备已下线（" + (data.sessions_revoked || 0) +
          " 个会话），需要重新登录"
        : "密码已修改，其他设备保持登录");
    }).catch(function (err) {
      busy(btn, false, "修改密码");
      showError(form, (err && err.message) || "修改失败，请重试");
    });
  });
  /* 新密码强度条（与注册/重置同规则） */
  (function () {
    var form = $("changePasswordForm");
    var pw = form.new_password;
    var bar = form.querySelector(".strength");
    pw.addEventListener("input", function () {
      bar.setAttribute("data-level", String(passwordLevel(pw.value)));
      var err = pw.value ? passwordError(pw.value,
        meData && meData.user ? meData.user.email : "") : "";
      fieldMsg(pw, err || (pw.value ? "这个密码可以" :
        "至少 10 位，字母、数字、符号至少混两种"), err ? "bad" : "good");
    });
  })();

  /* ---------- 入口开关（/public/status；失败静默按全显示） ----------
     只藏未登录的登录/注册入口；已登录的账号页不受影响。 */
  function applyEntryVisibility(v) {
    var loginTab = $("tabLogin"), registerTab = $("tabRegister");
    loginTab.hidden = !v.show_login;
    registerTab.hidden = !v.show_register;
    if (!v.show_login && !v.show_register) {
      document.querySelector(".tabs").hidden = true;
      $("panelLogin").hidden = true;
      $("panelRegister").hidden = true;
      $("panelReset").hidden = true;
      $("entryHiddenNote").hidden = false;
      return;
    }
    if (!v.show_login) showPanel("panelRegister");
    else if (!v.show_register) showPanel("panelLogin");
  }
  fetch(API + "/public/status", {
    credentials: "omit", referrerPolicy: "no-referrer"
  }).then(function (r) { return r.ok ? r.json() : null; })
    .then(function (data) {
      if (data) applyEntryVisibility(entryVisibility(data));
    }).catch(function () { /* 拉不到就全显示，不打扰 */ });


  /* ---------- 注销账号（冷静期；期内登录可撤销） ---------- */
  function renderDeletion(data) {
    var user = (data && data.user) || {};
    var requested = user.delete_requested_ms || null;
    var banner = $("deletionBanner");
    banner.hidden = !requested;
    $("dangerZone").hidden = !!requested;
    if (!requested) return;
    var purge = user.purge_after_ms ||
      (user.cooling_days != null
        ? requested + user.cooling_days * 86400000 : null);
    $("deletionBannerText").textContent =
      "你已在 " + fmtDate(requested) + " 提交注销" +
      (purge ? "，冷静期到 " + fmtDate(purge) +
        " 结束，之后账号会被匿名化清理、无法恢复。" : "。") +
      "现在撤销可以保留账号和权益。";
  }
  $("deleteAccountForm").addEventListener("submit", function (ev) {
    ev.preventDefault();
    var form = $("deleteAccountForm");
    showError(form, ""); formOk(form, "");
    if (!form.password.value) {
      fieldMsg(form.password, "请输入密码确认", "bad"); return;
    }
    if (!form.confirm.checked) {
      showError(form, "请先勾选「我明白注销后果」"); return;
    }
    var btn = form.querySelector('button[type="submit"]');
    busy(btn, true, "注销账号");
    api("/auth/delete-account", { auth: true, timeoutMs: 30000,
      body: { password: form.password.value } })
      .then(function (data) {
        busy(btn, false, "注销账号");
        if (!data.ok) {
          showError(form, data.error || "注销提交失败，请重试"); return;
        }
        form.password.value = ""; form.confirm.checked = false;
        if (meData && meData.user) {
          meData.user.delete_requested_ms = data.delete_requested_ms;
          meData.user.cooling_days = data.cooling_days;
          meData.user.purge_after_ms = data.purge_after_ms;
          renderDeletion(meData);
        }
        formOk($("deletionBanner"),
          "注销已提交，进入 " + (data.cooling_days != null
            ? data.cooling_days : 7) + " 天冷静期；期内登录这里可以撤销。");
      })
      .catch(function (err) {
        busy(btn, false, "注销账号");
        showError(form, (err && err.message) || "注销提交失败，请重试");
      });
  });
  $("cancelDeleteBtn").addEventListener("click", function () {
    var btn = $("cancelDeleteBtn"), banner = $("deletionBanner");
    showError(banner, ""); formOk(banner, "");
    busy(btn, true, "撤销注销，保留账号");
    api("/auth/cancel-delete", { auth: true, body: {} })
      .then(function (data) {
        busy(btn, false, "撤销注销，保留账号");
        if (!data.ok) {
          showError(banner, data.error || "撤销失败，请重试"); return;
        }
        if (meData && meData.user) {
          meData.user.delete_requested_ms = null;
          renderDeletion(meData);
        }
        formOk($("deleteAccountForm"), "已撤销注销，账号保留。");
        refreshMe();
      })
      .catch(function (err) {
        busy(btn, false, "撤销注销，保留账号");
        showError(banner, (err && err.message) || "撤销失败，请重试");
      });
  });

  $("logoutBtn").addEventListener("click", function () {
    api("/auth/logout", { auth: true, body: {} }).catch(function () {});
    setToken("");
    meData = null;
    $("meView").hidden = true;
    $("authView").hidden = false;
    if (!$("tabLogin").hidden) showPanel("panelLogin");
    else if (!$("tabRegister").hidden) showPanel("panelRegister");
  });

  /* 已有会话则直接进账号页 */
  if (token()) {
    api("/auth/me", { method: "GET", auth: true })
      .then(function (data) {
        if (data.ok) showMe(data);
        else setToken("");
      })
      .catch(function () {});
  }
})();
