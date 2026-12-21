import assert from "node:assert/strict";
import test from "node:test";
import {
  clampDockWidth,
  DOCK_DEFAULT,
  DOCK_MAX,
  DOCK_MIN,
  DOCK_MIN_MAIN_WIDTH,
  parseSavedDockWidth,
  resolveDockMaxWidth,
} from "./layoutBounds.ts";

test("resolveDockMaxWidth respects absolute bounds, container room, and viewport fallback", () => {
  assert.equal(resolveDockMaxWidth(2000), DOCK_MAX);
  assert.equal(resolveDockMaxWidth(1000), 1000 - DOCK_MIN_MAIN_WIDTH);
  assert.equal(resolveDockMaxWidth(500), DOCK_MIN);
  assert.equal(resolveDockMaxWidth(100), DOCK_MIN);
  assert.equal(resolveDockMaxWidth(undefined, 1000), 600);
  assert.equal(resolveDockMaxWidth(undefined, 2000), DOCK_MAX);
  assert.equal(resolveDockMaxWidth(undefined, 300), DOCK_MIN);
  assert.equal(resolveDockMaxWidth(undefined, undefined), DOCK_MAX);
  assert.equal(resolveDockMaxWidth(0, 1000), 600);
});

test("clampDockWidth clamps and rounds within bounds and container cap", () => {
  assert.equal(clampDockWidth(100), DOCK_MIN);
  assert.equal(clampDockWidth(9999), DOCK_MAX);
  assert.equal(clampDockWidth(420.6), 421);
  assert.equal(clampDockWidth(600, 480), 480);
  assert.equal(clampDockWidth(300, 200), DOCK_MIN);
  assert.equal(clampDockWidth(900, 1200), DOCK_MAX);
});

test("parseSavedDockWidth parses valid widths, clamps out-of-range values, and ignores bad data", () => {
  assert.equal(parseSavedDockWidth(null), DOCK_DEFAULT);
  assert.equal(parseSavedDockWidth(""), DOCK_DEFAULT);
  assert.equal(parseSavedDockWidth("   "), DOCK_DEFAULT);
  assert.equal(parseSavedDockWidth("NaN"), DOCK_DEFAULT);
  assert.equal(parseSavedDockWidth("-50"), DOCK_DEFAULT);
  assert.equal(parseSavedDockWidth("0"), DOCK_DEFAULT);
  assert.equal(parseSavedDockWidth("120"), DOCK_MIN);
  assert.equal(parseSavedDockWidth("1500"), DOCK_MAX);
  assert.equal(parseSavedDockWidth("512"), 512);
  assert.equal(parseSavedDockWidth("512.6"), 513);
});
