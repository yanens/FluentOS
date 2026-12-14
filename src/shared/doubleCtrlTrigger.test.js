import test from 'node:test';
import assert from 'node:assert/strict';
import { createDoubleCtrlTrigger, MAX_DOUBLE_GAP_MS } from './doubleCtrlTrigger.js';

const ev = (code, timeStamp, extra = {}) => ({ code, timeStamp, ...extra });
function setup(enabled = true) {
  let n = 0;
  const t = createDoubleCtrlTrigger({ isEnabled: () => enabled, onToggle: () => n++ });
  const tap = (at, hold = 60) => {
    t.keydown(ev('ControlLeft', at));
    t.keyup(ev('ControlLeft', at + hold));
  };
  return { t, tap, count: () => n };
}

test('two quick solo Left Ctrl taps toggle once', () => {
  const { tap, count } = setup();
  tap(0);
  tap(250);
  assert.equal(count(), 1);
  tap(600);
  assert.equal(count(), 1, 'a third tap starts a new pair');
  tap(800);
  assert.equal(count(), 2);
});

test('slow, long, chorded or pointer-interrupted taps never toggle', () => {
  const slow = setup();
  slow.tap(0);
  slow.tap(60 + MAX_DOUBLE_GAP_MS + 50);
  assert.equal(slow.count(), 0, 'too slow');
  const long = setup();
  long.tap(0, 400);
  long.tap(450);
  assert.equal(long.count(), 0, 'held > 350 ms');
  const chord = setup();
  chord.tap(0);
  chord.t.keydown(ev('ControlLeft', 150));
  chord.t.keydown(ev('KeyC', 170));
  chord.t.keyup(ev('ControlLeft', 200));
  assert.equal(chord.count(), 0, 'Ctrl+C');
  const click = setup();
  click.tap(0);
  click.t.keydown(ev('ControlLeft', 150));
  click.t.pointer();
  click.t.keyup(ev('ControlLeft', 200));
  assert.equal(click.count(), 0, 'Ctrl+Click');
  const right = setup();
  right.t.keydown(ev('ControlRight', 0));
  right.t.keyup(ev('ControlRight', 50));
  right.t.keydown(ev('ControlRight', 150));
  right.t.keyup(ev('ControlRight', 200));
  assert.equal(right.count(), 0, 'Right Ctrl is not the trigger');
  const off = setup(false);
  off.tap(0);
  off.tap(200);
  assert.equal(off.count(), 0, 'disabled');
});

test('auto-repeat keeps the first down time; blur forgets a half pair', () => {
  const { t, tap, count } = setup();
  t.keydown(ev('ControlLeft', 0));
  for (const at of [250, 280, 310, 340, 370]) t.keydown(ev('ControlLeft', at, { repeat: true }));
  t.keyup(ev('ControlLeft', 400));
  tap(500);
  assert.equal(count(), 0, 'the held press was not a tap');
  tap(1000);
  t.blur();
  tap(1200);
  assert.equal(count(), 0);
});
