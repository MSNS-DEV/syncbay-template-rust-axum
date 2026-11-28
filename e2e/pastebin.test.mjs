// End-to-end tests against `docker compose up` (default http://localhost:8080, override with E2E_BASE_URL).
// Run: cd e2e && npm ci && npx playwright install chromium && npm test
import { test, before, after } from "node:test";
import assert from "node:assert/strict";
import { mkdirSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright");

const BASE = (process.env.E2E_BASE_URL || "http://localhost:8080").replace(/\/$/, "");
const SHOTS = join(dirname(fileURLToPath(import.meta.url)), "..", "docs", "screenshots");
const VIEWPORT = { width: 1280, height: 800 };
mkdirSync(SHOTS, { recursive: true });

let browser;
before(async () => { browser = await chromium.launch(); });
after(async () => { await browser?.close(); });

async function newPage(opts = {}) {
  const ctx = await browser.newContext({ viewport: VIEWPORT, ...opts });
  return ctx.newPage();
}

const api = (path, init = {}) => fetch(BASE + path, init);
const createApi = (body) =>
  api("/api/pastes", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(body) });

test("health endpoint reports the database", async () => {
  const res = await api("/health");
  assert.equal(res.status, 200);
  assert.deepEqual(await res.json(), { status: "ok", checks: { db: "ok" } });
  assert.equal(res.headers.get("cache-control"), "no-store");
});

test("home page renders with security headers (light screenshot)", async () => {
  const page = await newPage({ colorScheme: "light" });
  const res = await page.goto(BASE + "/");
  assert.equal(res.status(), 200);
  const h = res.headers();
  assert.match(h["content-security-policy"], /frame-ancestors 'none'/);
  assert.equal(h["x-content-type-options"], "nosniff");
  assert.equal(h["referrer-policy"], "no-referrer");
  await page.getByRole("heading", { name: "New paste" }).waitFor();
  await page.getByRole("heading", { name: "Recent public pastes" }).waitFor();
  await page.screenshot({ path: join(SHOTS, "home-light.png") });
  await page.context().close();
});

test("create → view → raw → delete with token → 404 (UI)", async () => {
  const page = await newPage({ colorScheme: "light" });
  await page.goto(BASE + "/");
  const marker = `e2e-${Date.now().toString(36)}`;
  await page.getByLabel("Title").fill("E2E paste");
  await page.getByLabel("Language").selectOption("rust");
  await page.getByLabel("Expires after").selectOption("1h");
  await page.getByLabel("Content").fill(`fn main() {\n    println!("${marker}");\n}\n`);
  await page.getByRole("button", { name: "Create paste" }).click();
  await page.getByRole("heading", { name: "Paste created" }).waitFor();

  const url = await page.getByTestId("paste-url").inputValue();
  const token = await page.getByTestId("delete-token").inputValue();
  assert.match(url, /\/p\/[0-9A-Za-z]{10}$/);
  assert.match(token, /^[0-9a-f]{64}$/);
  const id = url.slice(-10);

  const view = await page.goto(`${BASE}/p/${id}`);
  assert.equal(view.status(), 200);
  await page.getByRole("heading", { name: "E2E paste" }).waitFor();
  assert.equal((await page.getByTestId("language").textContent()).trim(), "Rust");
  assert.equal(await page.locator("#code .line").count(), 4);
  await page.getByText(marker).waitFor();
  await page.screenshot({ path: join(SHOTS, "paste.png") });

  const raw = await api(`/raw/${id}`);
  assert.equal(raw.status, 200);
  assert.equal(raw.headers.get("content-type"), "text/plain; charset=utf-8");
  assert.equal(await raw.text(), `fn main() {\n    println!("${marker}");\n}\n`);

  // Wrong token is refused, the right one deletes.
  await page.getByText("Delete this paste").click();
  await page.getByLabel("Delete token").fill("0".repeat(64));
  const [bad] = await Promise.all([
    page.waitForResponse((r) => r.url().endsWith("/delete")),
    page.getByRole("button", { name: "Delete permanently" }).click(),
  ]);
  assert.equal(bad.status(), 403);
  await page.goto(`${BASE}/p/${id}`);
  await page.getByText("Delete this paste").click();
  await page.getByLabel("Delete token").fill(token);
  await page.getByRole("button", { name: "Delete permanently" }).click();
  await page.getByRole("heading", { name: "Paste deleted" }).waitFor();

  const gone = await page.goto(`${BASE}/p/${id}`);
  assert.equal(gone.status(), 404);
  await page.getByRole("heading", { name: "Paste not found" }).waitFor();
  assert.equal((await api(`/raw/${id}`)).status, 404);
  await page.context().close();
});

test("burn after reading: first view shows it, the second gets 410", async () => {
  const page = await newPage({ colorScheme: "light" });
  await page.goto(BASE + "/");
  await page.getByLabel("Content").fill("this message self-destructs");
  await page.getByLabel(/Burn after reading/).check();
  await page.getByRole("button", { name: "Create paste" }).click();
  await page.getByRole("heading", { name: "Paste created" }).waitFor();
  const url = await page.getByTestId("paste-url").inputValue();
  const id = url.slice(-10);

  await page.goto(`${BASE}/p/${id}`);
  await page.getByRole("heading", { name: "Burn after reading" }).waitFor();
  await page.getByRole("button", { name: "Show and destroy" }).click();
  await page.getByTestId("burned-notice").waitFor();
  await page.getByText("this message self-destructs").waitFor();

  const second = await page.goto(`${BASE}/p/${id}`);
  assert.equal(second.status(), 410);
  await page.getByRole("heading", { name: "This paste was burned" }).waitFor();
  assert.equal((await api(`/raw/${id}`)).status, 410);
  await page.context().close();
});

test("password-protected paste needs the password", async () => {
  const res = await createApi({ content: "top secret", password: "open sesame", title: "Locked" });
  assert.equal(res.status, 201);
  const { id, password_protected } = await res.json();
  assert.equal(password_protected, true);

  assert.equal((await api(`/api/pastes/${id}`)).status, 401);
  assert.equal((await api(`/raw/${id}`, { headers: { "x-paste-password": "wrong" } })).status, 403);
  const ok = await api(`/api/pastes/${id}`, { headers: { "x-paste-password": "open sesame" } });
  assert.equal(ok.status, 200);
  assert.equal((await ok.json()).content, "top secret");

  const page = await newPage({ colorScheme: "light" });
  await page.goto(`${BASE}/p/${id}`);
  await page.getByRole("heading", { name: "Password required" }).waitFor();
  assert.equal(await page.getByText("top secret").count(), 0);
  await page.getByLabel("Password", { exact: true }).fill("nope");
  await page.getByRole("button", { name: "Unlock" }).click();
  await page.getByRole("alert").filter({ hasText: "Wrong password" }).waitFor();
  await page.getByLabel("Password", { exact: true }).fill("open sesame");
  await page.getByRole("button", { name: "Unlock" }).click();
  await page.getByText("top secret").waitFor();
  await page.context().close();
});

test("JSON API: create, read, burn, delete with Bearer token", async () => {
  const res = await createApi({ content: "api paste", language: "text", expires_in: "10m", burn_after_read: true });
  assert.equal(res.status, 201);
  const c = await res.json();
  assert.match(c.id, /^[0-9A-Za-z]{10}$/);
  assert.ok(c.expires_at);
  const first = await api(`/api/pastes/${c.id}`);
  assert.equal(first.status, 200);
  assert.equal((await first.json()).burned, true);
  const second = await api(`/api/pastes/${c.id}`);
  assert.equal(second.status, 410);
  assert.equal((await second.json()).error, "gone");

  const k = await (await createApi({ content: "keep" })).json();
  assert.equal((await api(`/api/pastes/${k.id}`, { method: "DELETE" })).status, 401);
  assert.equal((await api(`/api/pastes/${k.id}`, { method: "DELETE", headers: { authorization: "Bearer nope" } })).status, 403);
  assert.equal((await api(`/api/pastes/${k.id}`, { method: "DELETE", headers: { authorization: `Bearer ${k.delete_token}` } })).status, 204);
  assert.equal((await api(`/api/pastes/${k.id}`)).status, 404);
});

test("oversize content is rejected (API 413, form shows an accessible error)", async () => {
  const big = "x".repeat(512 * 1024 + 1);
  const res = await createApi({ content: big });
  assert.equal(res.status, 413);
  assert.equal((await res.json()).error, "payload_too_large");

  const page = await newPage({ colorScheme: "light" });
  await page.goto(BASE + "/");
  await page.getByLabel("Title").fill("Too big");
  await page.getByLabel("Content").fill(big);
  await page.locator("#byte-count.over").waitFor();
  const [post] = await Promise.all([
    page.waitForResponse((r) => r.request().method() === "POST" && new URL(r.url()).pathname === "/"),
    page.getByRole("button", { name: "Create paste" }).click(),
  ]);
  assert.equal(post.status(), 413);
  await page.getByRole("alert").filter({ hasText: "the limit is 524288 bytes" }).waitFor();
  assert.equal(await page.getByLabel("Content").getAttribute("aria-invalid"), "true");
  assert.equal(await page.getByLabel("Title").inputValue(), "Too big");
  await page.screenshot({ path: join(SHOTS, "validation-error.png") });

  const empty = await createApi({ content: "   " });
  assert.equal(empty.status, 400);
  assert.equal((await empty.json()).field, "content");
  await page.context().close();
});

test("dark mode follows the system and the toggle overrides it", async () => {
  const page = await newPage({ colorScheme: "dark" });
  await page.goto(BASE + "/");
  const bg = () => page.evaluate(() => getComputedStyle(document.body).backgroundColor);
  assert.equal(await bg(), "rgb(11, 17, 32)");
  await page.screenshot({ path: join(SHOTS, "home-dark.png") });

  await page.getByRole("button", { name: "Switch to light mode" }).click();
  assert.equal(await bg(), "rgb(246, 247, 249)");
  await page.reload();
  assert.equal(await bg(), "rgb(246, 247, 249)", "theme choice should persist");
  await page.getByRole("button", { name: "Switch to dark mode" }).click();
  assert.equal(await bg(), "rgb(11, 17, 32)");
  await page.context().close();
});

test("layout fits a 360 px wide screen", async () => {
  const page = await newPage({ viewport: { width: 360, height: 740 } });
  const res = await createApi({ content: "a very long line ".repeat(200), title: "Narrow" });
  const { id } = await res.json();
  for (const path of ["/", `/p/${id}`]) {
    await page.goto(BASE + path);
    const overflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
    assert.ok(overflow <= 0, `${path} overflows by ${overflow}px`);
  }
  await page.context().close();
});
