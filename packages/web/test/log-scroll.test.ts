import assert from "node:assert/strict";
import { test } from "node:test";

import { createLogScroll } from "../src/log-scroll.ts";

test("reading older lines pauses auto-scroll only until the next tab is selected", () => {
  const scroll = createLogScroll();
  let top = 0;
  const log = {
    scrollHeight: 500,
    clientHeight: 100,
    get scrollTop() {
      return top;
    },
    set scrollTop(value: number) {
      top = Math.min(value, this.scrollHeight - this.clientHeight);
    },
  };

  scroll.onScroll("a", log);
  log.scrollHeight = 600;
  scroll.follow("a", log);
  assert.equal(log.scrollTop, 0);

  log.scrollHeight = log.clientHeight;
  scroll.follow("b", log);
  log.scrollHeight = 720;
  scroll.follow("b", log);
  assert.equal(log.scrollTop, 620);

  log.scrollHeight = 800;
  scroll.follow("a", log);
  assert.equal(log.scrollTop, 700);
});
