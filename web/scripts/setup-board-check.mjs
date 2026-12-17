// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The Setup page's board editor in a browser against a real daemon
// (`ks-printer serve --sim`, serving the built page): a copy of a shipped
// board with the board summary line (target, board hash, valid); an input's
// pin changed through the pin picker to a pin another input uses, the
// daemon's conflict diagnostic shown; fixed through the picker to a free
// pin, valid again with a new board hash; the mcu's chip facts; saved. Then
// a blank board with a chip: the draft has the required nodes and the
// first check names what is missing; on an STM32 it writes no bootloader,
// and the check asks for one, saying what each answer means. The user
// board directory must not hold `s4-skr`, `s4-blank` or `s4-blank-stm` yet; CONFIG_DIR, when given, is checked for
// the written file. A login is answered with PASSWORD (default: the
// default password) if the daemon asks for one. Needs a Chromium:
// CHROMIUM=/path/to/chrome (default: /snap/bin/chromium when present,
// else playwright's own). Screenshots go to SHOTS, if set.
//   CONFIG_DIR=/path/to/cfg node scripts/setup-board-check.mjs http://127.0.0.1:8780/setup/
import { chromium } from "playwright-core";
import { existsSync, readFileSync, mkdirSync } from "node:fs";
import { join } from "node:path";

const [base = "http://127.0.0.1:8780/setup/"] = process.argv.slice(2);
const cfgDir = process.env.CONFIG_DIR;
const shots = process.env.SHOTS;
if (shots) mkdirSync(shots, { recursive: true });
const exe =
  process.env.CHROMIUM ??
  (existsSync("/snap/bin/chromium") ? "/snap/bin/chromium" : undefined);
const browser = await chromium.launch({ executablePath: exe, headless: true });
let failed = 0;
function check(cond, what) {
  console.log(`${cond ? "ok  " : "FAIL"} ${what}`);
  if (!cond) failed++;
}
async function shot(name) {
  if (shots) await page.screenshot({ path: join(shots, `${name}.png`) });
}
/** Polls `f` until it is truthy or `ms` pass; its last value. */
async function until(f, ms = 10000) {
  const end = Date.now() + ms;
  let v;
  while (Date.now() < end) {
    v = await f();
    if (v) return v;
    await page.waitForTimeout(150);
  }
  return v;
}

const page = await (
  await browser.newContext({ viewport: { width: 1440, height: 1000 } })
).newPage();
const errors = [];
page.on("pageerror", (e) => errors.push(e.message));
page.on("console", (m) => m.type() === "error" && errors.push(m.text()));
const summary = async () =>
  (await page.getByTestId("board-summary").count())
    ? ((await page.getByTestId("board-summary").innerText()) ?? "")
    : "";
const hash = async () =>
  (await page.getByTestId("board-hash").count())
    ? await page.getByTestId("board-hash").getAttribute("title")
    : null;
const diagText = async () =>
  (await page.locator("[data-testid=editor]").innerText()).replace(
    /\u00a0/g,
    " ",
  );
/** Picks the tree row whose text starts with `name` and holds `arg`. */
async function selectRow(name, arg) {
  const row = page
    .locator("[data-testid=tree-row]")
    .filter({ hasText: arg })
    .filter({ has: page.locator(".nm", { hasText: new RegExp(`^${name}$`) }) });
  await row.first().click();
  await page.getByTestId("node-form").waitFor();
}
const tile = (v) =>
  page.locator(`[data-testid=node-form] [data-testid=pick][data-value="${v}"]`);
const message = async () =>
  (await page.getByTestId("save-message").count())
    ? ((await page.getByTestId("save-message").textContent()) ?? "")
    : "";

// 1. Home, after a login if one is asked for; New board as a copy.
await page.goto(`${base}#/`);
await until(
  async () =>
    (await page.getByTestId("home").count()) > 0 ||
    (await page.getByTestId("login").count()) > 0,
);
if (await page.getByTestId("login").count()) {
  await page.getByTestId("login-token").fill(process.env.PASSWORD ?? "kiseki");
  await page.getByTestId("login-submit").click();
  errors.length = 0;
}
await page.getByTestId("home").waitFor();
await page.getByTestId("home-new-board").click();
await page.getByTestId("new-board-id").fill("s4-skr");
await page.locator("[data-testid=new-board] input[value=copy]").check();
await page
  .locator("[data-testid=new-board] select")
  .first()
  .selectOption("btt-skr-mini-e3-v3.0");
await page.getByTestId("new-board-create").click();
await page.getByTestId("editor").waitFor();
check(
  (await page.getByTestId("editor").getAttribute("data-file")) ===
    "board:s4-skr",
  "the copy opens in its editor",
);

// 2. The summary line: chip, target, board hash, valid.
check(
  await until(async () => (await summary()).includes("valid")),
  `summary: "${(await summary()).trim()}"`,
);
const s = await summary();
check(
  s.includes("STM32G0B1RE") && s.includes("thumbv6m-none-eabi"),
  "summary names the chip and the build target",
);
const hash0 = await hash();
check(/^[0-9a-f]{16}$/.test(hash0 ?? ""), `the board hash is shown (${hash0})`);
await shot("1-copy-summary");

// 3. The mcu's chip facts and the chip picker.
await selectRow("mcu", "STM32G0B1RE");
check(
  await until(() => page.getByTestId("chip-facts").isVisible()),
  "the mcu shows what follows from the chip",
);
const facts = await page.getByTestId("chip-facts").innerText();
check(
  facts.includes("thumbv6m-none-eabi") && facts.includes("kiseki-fw-stm32"),
  "facts: build target and crate",
);
check(
  facts.includes("ADC") && facts.includes("not in"),
  "facts: what the tables do not know is said",
);
check(
  facts.includes("katapult") && facts.includes("0x2000"),
  "facts: the bootloader from the check",
);
check(
  (await tile("RP2040").count()) === 1 &&
    (await tile("STM32H723ZE").count()) === 1,
  "the chip picker lists the build table",
);
await shot("2-mcu-facts");

// 4. Z-STOP's pin through the picker: PC12 is PWR-DET's.
await selectRow("input", "Z-STOP");
check(
  await until(async () => (await tile("PC12").count()) === 1),
  "the pin picker offers PC12",
);
const pc12 = (await tile("PC12").innerText()).replace(/\s+/g, " ");
check(pc12.includes("PWR-DET"), `PC12's tile says who uses it: "${pc12}"`);
const pc2 = (await tile("PC2").innerText()).replace(/\s+/g, " ");
check(
  pc2.includes("Z.diag") && !pc2.includes("Z-STOP"),
  `the current pin's tile shows its other user only: "${pc2}"`,
);
await tile("PC12").click();
check(
  await until(async () =>
    (await diagText()).includes("MCU pin PC12 is used by"),
  ),
  "the daemon reports the pin conflict",
);
check(
  await until(async () => (await summary()).includes("error")),
  `summary shows the error: "${(await summary()).trim()}"`,
);
check(
  (await page
    .locator('[data-testid=node-form] input[data-field="prop:pin"]')
    .inputValue()) === "PC12",
  "the pin field holds PC12",
);
await shot("3-pin-conflict");

// 5. Fixed through the picker: PC14 (only a header's pin).
await selectRow("input", "Z-STOP");
const pc14 = (await tile("PC14").innerText()).replace(/\s+/g, " ");
check(
  pc14.includes("Z-PROBE.2") && !pc14.includes("used"),
  `PC14 is free, with its header alias: "${pc14}"`,
);
await tile("PC14").click();
check(
  await until(
    async () =>
      (await summary()).includes("valid") &&
      !(await summary()).includes("error"),
  ),
  `valid again: "${(await summary()).trim()}"`,
);
const hash1 = await until(async () => {
  const h = await hash();
  return h && h !== hash0 ? h : null;
});
check(!!hash1, `the board hash changed with the pin (${hash0} -> ${hash1})`);
await selectRow("input", "Z-STOP");
const pc14b = (await tile("PC14").innerText()).replace(/\s+/g, " ");
check(
  !pc14b.includes("used"),
  "the field’s own use is not shown as another user",
);
await shot("4-fixed");

// 6. A PWM output's picker puts the pins with its timer channel first.
await selectRow("pwm-output", "FAN0");
const first = page
  .locator("[data-testid=node-form] [data-testid=picker] details")
  .first();
check(
  await until(async () =>
    ((await first.locator("summary").innerText()) ?? "").includes(
      "Has the timer channel",
    ),
  ),
  `FAN0: the pins with its timer channel first: "${(await first.locator("summary").innerText()).trim()}"`,
);
await shot("5-pwm-picker");

// 7. Saved.
await page.getByTestId("save").click();
check(
  await until(async () => (await message()).includes("Saved")),
  `saved: "${(await message()).trim()}"`,
);
if (cfgDir) {
  const p = join(cfgDir, "boards/s4-skr.board.kdl");
  const t = existsSync(p) ? readFileSync(p, "utf8") : "";
  check(
    t.includes('input "Z-STOP" pin="PC14"'),
    "boards/s4-skr.board.kdl on disk has the new pin",
  );
}

// 8. A blank board with a chip: the required nodes, and the check names
// what is missing.
await page.goto(`${base}#/`);
await page.getByTestId("home").waitFor();
await page.getByTestId("home-new-board").click();
await page.getByTestId("new-board-id").fill("s4-blank");
await page.locator("[data-testid=new-board] input[value=blank]").check();
await page.getByTestId("new-board-chip").fill("RP2040");
check(
  await until(async () =>
    (await page.getByTestId("new-board-chip-help").innerText()).includes(
      "thumbv6m-none-eabi",
    ),
  ),
  "New board names the chip’s build target",
);
await page.getByTestId("new-board-create").click();
await page.getByTestId("editor").waitFor();
await page.getByTestId("view-raw").click();
const raw = (await page.getByTestId("raw-editor").innerText()).replace(
  /\u00a0/g,
  " ",
);
check(
  raw.includes("board {") &&
    raw.includes('mcu "RP2040"') &&
    raw.includes('bootloader "none"'),
  "the blank draft has board and mcu with its bootloader",
);
check(
  await until(async () => (await diagText()).includes("needs `flash-kib`")),
  "the first check names the missing flash size",
);
check(!(await diagText()).includes("not valid KDL"), "the draft parses");
await page.getByTestId("view-tree").click();
await selectRow("mcu", "RP2040");
check(
  await until(() => page.getByTestId("chip-facts").isVisible()),
  "the blank board shows the chip facts",
);
await shot("6-blank-board");

// 9. A blank STM32 board: no bootloader or flash size the user did not
// choose; the check asks for both, the bootloader's help says what each
// answer means. Step 8's draft is not saved: leave it.
await page.goto(`${base}#/`);
const discard = page.getByRole("button", { name: "Discard the draft" });
if (await until(() => discard.isVisible(), 3000)) await discard.click();
await page.getByTestId("home").waitFor();
await page.getByTestId("home-new-board").click();
await page.getByTestId("new-board-id").fill("s4-blank-stm");
await page.locator("[data-testid=new-board] input[value=blank]").check();
await page.getByTestId("new-board-chip").fill("STM32G0B1RE");
await page.getByTestId("new-board-create").click();
await page.getByTestId("editor").waitFor();
await page.getByTestId("view-raw").click();
const rawStm = (await page.getByTestId("raw-editor").innerText()).replace(
  /\u00a0/g,
  " ",
);
check(
  rawStm.includes('mcu "STM32G0B1RE"') &&
    !rawStm.includes("bootloader") &&
    !rawStm.includes("flash-kib"),
  "the blank STM32 draft states no bootloader and no flash size",
);
check(
  await until(async () => {
    const d = await diagText();
    return d.includes("needs `bootloader`") && d.includes("as the board ships");
  }),
  "the check asks for the bootloader and says what each answer means",
);
await shot("7-blank-stm32");

check(
  errors.length === 0,
  `no page errors${errors.length ? `: ${errors.join(" | ")}` : ""}`,
);
await browser.close();
console.log(failed ? `${failed} failed` : "all passed");
process.exit(failed ? 1 : 0);
