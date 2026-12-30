import assert from "node:assert/strict";
import test from "node:test";
import { updateNews } from "../web/update-news.js";

const status = (more) => ({ version: "0.12.0", latest: "0.13.0", state: "installed", automatic: true, can_install: true, ...more });

test("a version that is ready is told once", () => {
  const news = updateNews(status(), null);
  assert.equal(news.text, "Version 0.13.0 is ready. Restart when it suits you.");
  assert.equal(updateNews(status(), news.key), null);
  assert.ok(updateNews(status({ latest: "0.14.0" }), news.key));
});

test("a version that the player has to get is told, and again when it is ready", () => {
  for (const by of [{ automatic: false }, { can_install: false }]) {
    const news = updateNews(status({ state: "available", ...by }), null);
    assert.equal(news.text, "Version 0.13.0 is available.");
    assert.equal(updateNews(status({ state: "available", ...by }), news.key), null);
    assert.ok(updateNews(status(by), news.key));
  }
});

test("nothing is said when there is nothing for the player to do", () => {
  assert.equal(updateNews(status({ state: "available" }), null), null);
  for (const state of ["off", "current", "downloading", "failed"]) assert.equal(updateNews(status({ state }), null), null);
  for (const latest of [null, "0.12.0"]) assert.equal(updateNews(status({ latest }), null), null);
});
