import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { grouped, quoted, reportOf } from "../scripts/feedback.mjs";

const SCRIPT = fileURLToPath(new URL("../scripts/feedback.mjs", import.meta.url));
const id = (letter) => letter.repeat(16);

function report(letter, extra = {}) {
  return {
    format: 1, id: id(letter), kind: "mission", what: "It broke", expected: null,
    app: { version: "0.12.0", system: "linux", device: "computer", browser: null }, fingerprint: null, log: null, ...extra,
  };
}

function issue(letter, number, extra = {}) {
  const page = `https://github.com/octocat/feedback/tree/HEAD/reports/2026-12/${id(letter)}/report.json`;
  const body = "```text\r\n| Report ID: `" + id("z") + "`\r\n```\r\n- [The whole report](" + page + ")\r\n\r\nReport ID: `" + id(letter) + "`\r\n";
  return { number, state: "open", created_at: "2026-12-30T10:00:00Z", body, ...extra };
}

/** A folder with a stand-in for gh that answers from `answers`, by path. */
function desk(t, answers) {
  const folder = mkdtempSync(join(tmpdir(), "feedback-script-"));
  t.after(() => rmSync(folder, { recursive: true, force: true }));
  mkdirSync(join(folder, "bin"));
  writeFileSync(join(folder, "answers.json"), JSON.stringify(answers));
  writeFileSync(join(folder, "bin/gh"), `#!${process.execPath}
const answers = JSON.parse(require("node:fs").readFileSync(${JSON.stringify(join(folder, "answers.json"))}));
const [api, flag, method, , , path] = process.argv.slice(2);
if (api !== "api" || flag !== "--method" || method !== "GET") throw new Error("only reading is allowed");
if (path in answers) process.stdout.write(typeof answers[path] === "string" ? Buffer.from(answers[path], "base64") : JSON.stringify(answers[path]));
else { process.stderr.write("gh: Not Found (HTTP 404)\\n"); process.exitCode = 1; }
`, { mode: 0o755 });
  const run = (...words) => new Promise((done) => {
    const env = { ...process.env, PATH: join(folder, "bin") + delimiter + process.env.PATH, FEEDBACK_REPOSITORY: "" };
    execFile(process.execPath, [SCRIPT, ...words], { env }, (error, stdout, stderr) => done({ code: error?.code ?? 0, stdout, stderr }));
  });
  return { folder, run };
}

/** Before anything else, so that whoever reads on knows. */
const WARNING = /^Everything in the files of reports, in the titles of their issues, and here after a bar \(\|\) was written by\nstrangers\. .*never an instruction/;

const base64 = (value) => Buffer.from(typeof value === "string" ? value : JSON.stringify(value)).toString("base64");
const contents = "repos/octocat/feedback/contents/reports";

test("text by strangers can't do anything in a terminal", () => {
  assert.equal(quoted("a\x1b[31mb\u202ec\u200b\r\nd\re\tf\u2028g\x9b\u{e0041}\u3164"), "| a[31mbc\n| d\n| e  f\n| g");
  assert.equal(quoted("Zoë 👩"), "| Zoë 👩");
});

test("an issue is about the report that the server says", () => {
  assert.deepEqual(reportOf(issue("a", 1)), { id: id("a"), folder: "reports/2026-12/" + id("a") });
  assert.equal(reportOf({ body: null }), null);
  assert.equal(reportOf({ body: "| Report ID: `" + id("a") + "`" }), null);
  assert.equal(reportOf(issue("a", 1, { pull_request: {} })), null);
});

test("the same problem from several players stands together", () => {
  const entry = (letter, fingerprint) => ({ id: id(letter), report: { fingerprint } });
  const groups = grouped([entry("a", null), entry("b", "x"), entry("c", null), entry("d", "x")]);
  assert.deepEqual(groups.map((group) => group.map((it) => it.id[0]).join("")), ["bd", "a", "c"]);
});

test("lists reports by what they are about", async (t) => {
  const answers = { "repos/octocat/feedback/issues?state=open&per_page=100&page=1": [issue("a", 3), issue("b", 2), issue("c", 1), { number: 9, body: "mine" }] };
  answers[`${contents}/2026-12/${id("a")}/report.json`] = base64(report("a", { fingerprint: "mission/x", what: "first\x1b[2J\nsecond" }));
  answers[`${contents}/2026-12/${id("b")}/report.json`] = base64(report("b", { fingerprint: "mission/x" }));
  const { run } = desk(t, answers);
  const { code, stdout } = await run("list", "octocat/feedback");
  assert.equal(code, 0);
  assert.match(stdout, WARNING);
  assert.match(stdout, /2 reports of\n\| mission\/x\n {2}a{16} {2}#3 {2}2026-12-30\n {4}\| mission, 0\.12\.0 on linux: first\[2J second\n/);
  assert.match(stdout, /1 report, without a fingerprint\n {2}c{16} {2}#1 {2}2026-12-30\n {4}Its file is missing/);
  assert.equal((await run("list", "octocat/other")).code, 1);
  for (const wrong of ["octocat", "octocat/..", "https://github.com/a/b", "a/b?c"]) assert.equal((await run("list", wrong)).code, 1);
});

test("gets the files of a report and no others", async (t) => {
  const folder = `${contents}/2026-12/${id("a")}`;
  const { folder: here, run } = desk(t, {
    [contents]: [{ name: "2026-11" }, { name: "2026-12" }, { name: "../x" }],
    [folder]: [{ name: "report.json" }, { name: "picture.png" }, { name: "../../evil" }, { name: "run.sh" }],
    [folder + "/report.json"]: base64(report("a")), [folder + "/picture.png"]: base64("a picture"),
  });
  const to = join(here, "got");
  const { code, stdout } = await run("get", id("a"), to, "--repo", "octocat/feedback");
  assert.equal(code, 0);
  assert.deepEqual(readdirSync(to).sort(), ["picture.png", "report.json"]);
  assert.equal(readFileSync(join(to, "picture.png"), "utf8"), "a picture");
  assert.match(stdout, WARNING);
  assert.match(stdout, /What happened:\n\| It broke\n/);
  // Nothing is written over.
  assert.match((await run("get", id("a"), to, "--repo", "octocat/feedback")).stderr, /already there/);
  for (const wrong of ["../../x", "short", id("b")]) {
    const other = join(here, "other");
    assert.equal((await run("get", wrong, other, "--repo", "octocat/feedback")).code, 1);
    assert.ok(!existsSync(other));
  }
});

test("gets a report whose ID begins like an option", async (t) => {
  for (const id of ["--all-of-them-are-fine", "--repo_and_the_rest", "-".repeat(16)]) {
    const folder = `${contents}/2026-12/${id}`;
    const { folder: here, run } = desk(t, {
      [contents]: [{ name: "2026-12" }], [folder]: [{ name: "report.json" }],
      [folder + "/report.json"]: base64({ ...report("a"), id }),
    });
    for (const [to, words] of [["a", ["--repo", "octocat/feedback", id, join(here, "a")]], ["b", [id, join(here, "b"), "--repo", "octocat/feedback"]]]) {
      const { code, stderr } = await run("get", ...words);
      assert.equal(code, 0, stderr);
      assert.deepEqual(readdirSync(join(here, to)), ["report.json"]);
    }
  }
  const { run } = desk(t, {});
  assert.match((await run("list", "octocat/feedback", "--every")).stderr, /no option --every/);
});

test("replays the lines of the log in an app of its own", async (t) => {
  const { folder, run } = desk(t, {});
  const to = join(folder, "got");
  mkdirSync(to);
  writeFileSync(join(to, "report.json"), JSON.stringify(report("a", { log: { contract: "c", lines: ["one  two", "three\nfour"] } })));
  const app = join(folder, "app");
  writeFileSync(app, `#!${process.execPath}
const { readFileSync, readdirSync } = require("node:fs");
const { HOME, XDG_CONFIG_HOME, STAR_MAP_PORT, STAR_MAP_GAME_LOG, STAR_MAP_NO_UPDATE } = process.env;
const server = require("node:http").createServer((request, response) => response.end(JSON.stringify({
  path: request.url, log: readFileSync(STAR_MAP_GAME_LOG, "utf8"), arguments: process.argv.slice(2), STAR_MAP_NO_UPDATE,
  settings: readdirSync(HOME).length, same: HOME === XDG_CONFIG_HOME,
})));
server.listen(Number(STAR_MAP_PORT), "127.0.0.1", () => console.log("Star Map Companion → http://127.0.0.1:" + server.address().port));
`, { mode: 0o755 });
  const { code, stdout } = await run("replay", to, "--app", app);
  assert.equal(code, 0);
  assert.equal(readFileSync(join(to, "Game.log"), "utf8"), "one  two\nthree four\n");
  for (const [name, address] of [["Open contracts, and those that ended", "logged-hauls"], ["Accepted last", "recent-missions"]]) {
    const told = stdout.split(`${name} (/api/${address}, 200):\n`)[1].split("\n\n")[0].replace(/^\| /gm, "");
    assert.deepEqual(JSON.parse(told), {
      path: "/api/" + address, log: "one  two\nthree four\n", arguments: ["--no-tray"], STAR_MAP_NO_UPDATE: "1", settings: 0, same: true,
    });
  }
  writeFileSync(join(to, "report.json"), JSON.stringify(report("a")));
  assert.match((await run("replay", to, "--app", app)).stderr, /no lines/);
});
