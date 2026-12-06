// Drives the running VellTeX window through WebView2's DevTools port (UI smoke testing).
// Start the app with VELLTEX_DEVTOOLS_PORT=9222, then:
//   node scripts/ui-drive.mjs '[["shot","out.png"],["click","text=New project"],["eval","document.title"]]'
// Steps: ["shot", file] | ["click", cssSelector | "text=Visible text"] | ["type", selector, text] |
//        ["key", "Control+Enter"] | ["wait", ms] | ["eval", jsExpression] | ["waitfor", selector|text=, timeoutMs]
import puppeteer from "puppeteer-core";
import fs from "node:fs";

const raw = process.argv[2] ?? "[]";
const steps = JSON.parse(raw.startsWith("@") ? fs.readFileSync(raw.slice(1), "utf8") : raw);
const port = process.env.VT_PORT ?? "9222";
const browser = await puppeteer.connect({ browserURL: `http://127.0.0.1:${port}`, defaultViewport: null });
try {
  const pages = await browser.pages();
  const page = pages.find((p) => /localhost:1420|tauri\.localhost/.test(p.url())) ?? pages[0];
  if (!page) throw new Error("No DevTools target page found");

  async function find(sel) {
    if (sel.startsWith("text=")) {
      const t = sel.slice(5);
      const h = await page.evaluateHandle((t) => {
        const all = [...document.querySelectorAll("button, a, div, span, label, td, li, h1, h2, h3, option")];
        const cands = all.filter((e) => e.offsetParent !== null && e.textContent.trim() === t);
        return cands[cands.length - 1] ?? all.find((e) => e.offsetParent !== null && e.textContent.trim().startsWith(t)) ?? null;
      }, t);
      const el = h.asElement();
      if (!el) throw new Error(`not found: ${sel}`);
      return el;
    }
    const el = await page.$(sel);
    if (!el) throw new Error(`not found: ${sel}`);
    return el;
  }

  for (const [cmd, a, b] of steps) {
    try {
      if (cmd === "shot") await page.screenshot({ path: a });
      else if (cmd === "click") await (await find(a)).click();
      else if (cmd === "dblclick") await (await find(a)).click({ count: 2 });
      else if (cmd === "type") { if (a) await (await find(a)).click(); await page.keyboard.type(b, { delay: 5 }); }
      else if (cmd === "key") {
        const parts = a.split("+");
        const main = parts.pop();
        for (const m of parts) await page.keyboard.down(m);
        await page.keyboard.press(main);
        for (const m of parts.reverse()) await page.keyboard.up(m);
      }
      else if (cmd === "wait") await new Promise((r) => setTimeout(r, a));
      else if (cmd === "waitfor") {
        const end = Date.now() + (b ?? 15000);
        for (;;) {
          try { await find(a); break; } catch (e) { if (Date.now() > end) throw e; await new Promise((r) => setTimeout(r, 200)); }
        }
      } else if (cmd === "eval") console.log(JSON.stringify(await page.evaluate(a)));
      else throw new Error(`Unknown UI step: ${cmd}`);
      console.error(`ok: ${cmd} ${a ?? ""}`);
    } catch (e) {
      process.exitCode = 1;
      console.error(`FAIL: ${cmd} ${a ?? ""}: ${e.message}`);
      break;
    }
  }
} finally {
  await browser.disconnect();
}
