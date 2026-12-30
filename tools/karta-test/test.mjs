// Перевірка офлайн-карти karta.html у jsdom (браузер не потрібен):
//  1) демо від кнопки «Демо» проходить усі кроки до кінця й повертає карту як була;
//  2) «Крок назад», «Пауза», «Вийти з демо», Esc і автозапуск ?demo=1 працюють;
//  3) кожна кнопка й галочка інтерфейсу натискається без помилок.
// Запуск: node test.mjs шлях/до/karta.html [ще.html …]
import { JSDOM, VirtualConsole } from "jsdom";
import { readFileSync } from "node:fs";
import assert from "node:assert/strict";

const files = process.argv.slice(2);
if (!files.length) { console.error("вкажіть шлях до karta.html"); process.exit(2); }
const sleep = ms => new Promise(r => setTimeout(r, ms));

function open(html, query = "") {
  const errors = [];
  const vc = new VirtualConsole();
  vc.on("jsdomError", e => errors.push(String(e && (e.stack || e.message) || e)));
  vc.on("error", e => errors.push("console.error: " + e));
  const dom = new JSDOM(html, {
    url: "file:///demo/karta.html" + query,
    runScripts: "dangerously",
    pretendToBeVisual: true,
    virtualConsole: vc,
    beforeParse(w) {
      // у jsdom немає canvas: малювання замінюємо порожніми викликами
      const noop = new Proxy(function () {}, { get: () => noop, set: () => true, apply: () => undefined });
      w.HTMLCanvasElement.prototype.getContext = () => noop;
      w.HTMLElement.prototype.setPointerCapture = () => {};
      w.addEventListener("error", e => errors.push("error: " + (e.error && e.error.stack || e.message)));
      // будь-яка спроба звернутися в мережу — помилка тесту
      w.fetch = () => { errors.push("спроба fetch"); return Promise.reject(new Error("offline")); };
    },
  });
  return { dom, w: dom.window, d: dom.window.document, errors };
}

const $ = (d, id) => d.getElementById(id);
const stepText = d => $(d, "demostep").textContent;
const shown = (w, el) => w.getComputedStyle(el).display !== "none";
function state(w, d) {
  return {
    view: w.eval("[scale, cx, cy].map(v => +v.toFixed(9)).join(',')"),
    boxes: [...d.querySelectorAll("#layers input")].map(c => c.checked).join(","),
    notices: $(d, "ntext").style.display,
    info: $(d, "info").style.display,
  };
}

let checks = 0;
const ok = (c, m) => { assert.ok(c, m); checks++; };

for (const file of files) {
  const html = readFileSync(file, "utf8");
  console.log("━━ " + file);

  // ── 1. Демо від кнопки до кінця ──
  {
    const { w, d, errors } = open(html);
    await sleep(50);
    const before = state(w, d);
    ok(!shown(w, $(d, "demobar")), "панель демо спершу схована");
    const hasHazards = d.querySelectorAll("#layers label").length && /Небезпечні зони/.test($(d, "layers").textContent);
    if (hasHazards) ok(/не виявляє мін/.test($(d, "ntext").textContent), "застереження про міни на карті");
    $(d, "demo").click();
    ok(shown(w, $(d, "demobar")), "панель демо з'явилася");
    const m = stepText(d).match(/^Крок 1 з (\d+): /);
    ok(m, "підпис першого кроку: " + stepText(d));
    const n = +m[1];
    ok(n >= 6, "кроків не менше 6");
    const seen = [];
    for (let i = 1; i <= n; i++) {
      const t = stepText(d);
      ok(t.startsWith(`Крок ${i} з ${n}: `), `крок ${i}: ${t}`);
      seen.push(t);
      ok(d.querySelector(".demo-hl"), `крок ${i} підсвічує елемент`);
      if (/Вимикаю шар/.test(t)) ok([...d.querySelectorAll("#layers input")].some(c => !c.checked), "шар вимкнено");
      if (/Вмикаю шар/.test(t)) ok([...d.querySelectorAll("#layers input")].every(c => c.checked), "шар увімкнено назад");
      if (/мінної небезпеки/.test(t)) {
        ok(shown(w, $(d, "info")), "відомості про зону показано");
        ok(/Виключено з маршруту\. Не заїжджати\./.test($(d, "info").textContent), "зона виключена, «не заїжджати»");
        ok(/не виявляє мін/.test(t), "у підписі — застереження");
      }
      if (/лінії маршруту/.test(t)) ok(/Маршрут/.test($(d, "info").textContent), "відомості про маршрут");
      if (/«×» згортає/.test(t)) ok($(d, "ntext").style.display === "none", "застереження згорнуто");
      if (/знову видно/.test(t)) ok($(d, "ntext").style.display !== "none", "застереження розгорнуто");
      await sleep(5);
      $(d, "dnext").click();
    }
    ok(!shown(w, $(d, "demobar")), "після останнього кроку демо закрилося");
    ok(!d.querySelector(".demo-hl") && !shown(w, $(d, "finger")), "підсвічування прибрано");
    assert.deepEqual(state(w, d), before, "карта повернулася як до демо"); checks++;
    if (hasHazards) ok(seen.some(t => /мінної небезпеки/.test(t)), "демо показало мінну зону");
    console.log(`  демо: ${n} кроків пройдено`);
    for (const t of seen) console.log("    · " + t);

    // ── 2. Крок назад, пауза, вихід, Esc ──
    $(d, "demo").click();
    $(d, "dnext").click(); $(d, "dnext").click();
    ok(stepText(d).startsWith("Крок 3 "), "Далі ×2 → крок 3");
    $(d, "dback").click();
    ok(stepText(d).startsWith("Крок 2 "), "Крок назад → крок 2");
    ok([...d.querySelectorAll("#layers input")].some(c => !c.checked) || !/Вимикаю/.test(stepText(d)), "крок 2 повторено");
    $(d, "dback").click(); $(d, "dback").click();
    ok(stepText(d).startsWith("Крок 1 "), "назад не далі за перший крок");
    $(d, "dpause").click();
    ok($(d, "dpause").textContent === "Продовжити", "Пауза → «Продовжити»");
    $(d, "dpause").click();
    ok($(d, "dpause").textContent === "Пауза", "Продовжити → «Пауза»");
    $(d, "dnext").click(); $(d, "dnext").click(); $(d, "dnext").click();
    $(d, "dexit").click();
    ok(!shown(w, $(d, "demobar")), "Вийти з демо");
    assert.deepEqual(state(w, d), before, "після виходу посеред демо карта як була"); checks++;
    $(d, "demo").click(); $(d, "dnext").click();
    w.dispatchEvent(new w.KeyboardEvent("keydown", { key: "Escape" }));
    ok(!shown(w, $(d, "demobar")), "Esc виходить із демо");
    assert.deepEqual(state(w, d), before, "після Esc карта як була"); checks++;
    assert.deepEqual(errors, [], "без помилок JavaScript"); checks++;
    w.close();
  }

  // ── 3. Автозапуск ?demo=1, сам іде вперед, пауза зупиняє ──
  {
    const { w, d, errors } = open(html, "?demo=1&delay=500");
    await sleep(50);
    ok(shown(w, $(d, "demobar")) && stepText(d).startsWith("Крок 1 "), "?demo=1 запускає демо");
    await sleep(1300);
    const k = +stepText(d).match(/^Крок (\d+)/)[1];
    ok(k >= 2, "демо само переходить до наступних кроків (зараз " + k + ")");
    $(d, "dpause").click();
    const t = stepText(d);
    await sleep(1200);
    ok(stepText(d) === t, "на паузі кроки не змінюються");
    $(d, "dpause").click();
    await sleep(700);
    ok(stepText(d) !== t || !shown(w, $(d, "demobar")), "після «Продовжити» демо йде далі");
    $(d, "dexit").click();
    assert.deepEqual(errors, [], "без помилок JavaScript (автозапуск)"); checks++;
    w.close();
  }

  // ── 4. Кожна кнопка й галочка ──
  {
    const { w, d, errors } = open(html);
    await sleep(50);
    const clicked = [];
    const name = el => el.id ? "#" + el.id : (el.type === "checkbox" ? "галочка «" + el.parentNode.textContent.trim() + "»" : el.textContent.trim());
    const press = (el, why) => { el.click(); clicked.push(why || name(el)); };
    for (const pass of ["звичайний режим", "під час демо"]) {
      if (pass === "під час демо") press($(d, "demo"), "#demo (запуск)");
      for (const el of [...d.querySelectorAll("button, input")]) {
        if (el.id === "demo" || el.id === "dexit") continue; // їх окремо нижче
        if (pass === "звичайний режим" && el.closest("#demobar")) { press(el, "#" + el.id + " (без демо — нічого не робить)"); continue; }
        press(el); if (el.type === "checkbox") press(el, name(el) + " (назад)");
      }
      // кнопка «Закрити» з'являється лише у відомостях після торкання об'єкта
      const pt = w.eval("routeLine ? toScreen(routeLine[0]) : [innerWidth / 2, innerHeight / 2]");
      w.eval(`tapAt(${pt[0]}, ${pt[1]})`);
      const close = $(d, "info").querySelector("button");
      if (close) { press(close, "Закрити (відомості)"); ok(!shown(w, $(d, "info")), "«Закрити» ховає відомості"); }
      if (pass === "під час демо") press($(d, "dexit"));
    }
    press($(d, "dexit"), "#dexit (без демо — нічого не робить)");
    for (const key of ["+", "=", "-", "ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Escape"])
      w.dispatchEvent(new w.KeyboardEvent("keydown", { key }));
    w.dispatchEvent(new w.Event("resize"));
    $(d, "map").dispatchEvent(new w.WheelEvent("wheel", { deltaY: -120, clientX: 100, clientY: 100, cancelable: true }));
    await sleep(50);
    const all = d.querySelectorAll("button, input").length;
    ok(all >= 8, "кнопок і галочок знайдено: " + all);
    assert.deepEqual(errors, [], "жодна кнопка не дала помилки JavaScript"); checks++;
    console.log(`  кнопки й галочки: ${all} на сторінці, натиснень ${clicked.length}: ${[...new Set(clicked)].join(", ")}`);
    w.close();
  }
}
console.log(`Усе гаразд: перевірок ${checks}.`);
