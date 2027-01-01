import { TwoSkies, duration, stepsPerSecond } from "game/pair.js";
import { Dish, frame } from "game/view.js";
import { resolveFilter, resolveBlank } from "game/colors.js";

const get = id => document.getElementById(id);
const bytes = id => Uint8Array.from(atob(get(id).textContent.trim()), c => c.charCodeAt(0));
const set = (el, value) => { if (el.textContent !== value) el.textContent = value; };
const options = [...document.querySelectorAll("[data-power]")];
const reduced = matchMedia("(prefers-reduced-motion: reduce)");
const starts = [43, 7, 77, 404, 88];

function message(text) {
  set(get("result"), text);
}

function report(left, right, step) {
  if (step === 0) return "Both worlds start with " + left + " creatures.";
  if (left === right) return "Both worlds have the same number of creatures.";
  const gap = Math.abs(left - right);
  return "The second world has " + gap + (left < right ? " more" : " fewer") +
    (gap === 1 ? " creature." : " creatures.");
}

function failed(error) {
  console.error("Could not draw the worlds.", error?.message);
  get("loading").hidden = false;
  set(get("loading"), "The worlds could not open. Try a current browser with WebAssembly and graphics enabled.");
  get("controls").hidden = document.querySelector(".dishes").hidden = true;
  get("new").disabled = true;
  message("");
}

async function open() {
  const laws = JSON.parse(new TextDecoder().decode(bytes("laws")));
  const palette = resolveFilter(laws);
  document.documentElement.style.setProperty("--field", palette.field);
  document.documentElement.style.setProperty("--field-center", palette.fieldCenter);
  document.documentElement.style.setProperty("--field-edge", palette.fieldEdge);
  document.documentElement.style.setProperty("--specimen", palette.specimen);
  const { instance } = await WebAssembly.instantiate(bytes("engine"));
  let index = 0;
  let power = 1.22;
  let pair = await TwoSkies.start(instance, laws, starts[index], power);
  const range = get("time");
  const run = get("run");
  const blank = resolveBlank(laws);
  document.querySelector(".dishes").hidden = false;
  const dishes = ["left", "right"].map(id => new Dish(get(id), palette, blank, laws));
  const lenses = [...document.querySelectorAll(".lens")];
  let fullView = null;
  let focus = null;
  let playing = false;
  let step = 0;
  let previous = null;
  let accumulator = 0;
  let requested = false;
  let refresh = true;
  let stopped = false;

  function drawSoon(force = true) {
    if (force) refresh = true;
    if (requested || document.hidden || stopped) return;
    requested = true;
    requestAnimationFrame(now => draw(now).catch((error) => {
      stopped = true;
      failed(error);
    }));
  }

  function pause() {
    playing = false;
    previous = null;
    accumulator = 0;
  }

  async function draw(now) {
    requested = false;
    if (document.hidden) return;
    if (playing && previous !== null) {
      accumulator += Math.min(100, Math.max(0, now - previous)) * stepsPerSecond / 1000;
      const count = Math.floor(accumulator);
      if (!count && !refresh) {
        previous = now;
        drawSoon(false);
        return;
      }
      step = Math.min(duration, step + count);
      accumulator -= count;
    }
    previous = now;
    if (step === duration) pause();

    const worlds = await pair.at(step);
    fullView = frame(worlds);
    const lens = focus || fullView;
    const totals = [];
    for (const [i, world] of worlds.entries()) {
      dishes[i].draw(world, lens, step * 1000 / stepsPerSecond, reduced.matches, refresh || !playing);
      const count = world.creatures.count;
      totals.push(count);
      set(get(i ? "right-count" : "left-count"), count + (count === 1 ? " creature" : " creatures"));
    }
    range.value = String(step);
    const seconds = (step / stepsPerSecond).toFixed(1);
    const length = duration / stepsPerSecond;
    const time = seconds + " of " + length + " seconds";
    if (range.getAttribute("aria-valuetext") !== time) range.setAttribute("aria-valuetext", time);
    set(get("clock"), seconds + " / " + length + " s");
    set(run, playing ? "Pause" : step === duration ? "Replay" : step > 0 ? "Resume" : "Play");
    set(get("pair"), "Pair " + (index + 1) + " of " + starts.length);
    if (!playing || refresh) message(playing ? "Watching both worlds." : report(...totals, step));
    refresh = false;
    if (playing) drawSoon(false);
  }

  function zoom(target) {
    focus = target;
    for (const lens of lenses) lens.setAttribute("aria-pressed", String(Boolean(focus)));
    set(get("lens-hint"), focus
      ? "Close view. The counts still include every creature. Tap again to pull back."
      : "Tap a world to see the same spot up close in both. Tap again to pull back.");
    drawSoon();
  }

  for (const button of lenses) {
    button.addEventListener("click", event => {
      if (!fullView) return;
      if (focus) return zoom(null);
      const rect = button.getBoundingClientRect();
      const dx = event.detail ? (event.clientX - rect.left) / rect.width - 0.5 : 0;
      const dy = event.detail ? (event.clientY - rect.top) / rect.height - 0.5 : 0;
      zoom({
        x: fullView.x + dx * fullView.width,
        y: fullView.y + dy * fullView.width,
        width: Math.max(72, fullView.width / 2.6),
      });
    });
  }

  run.addEventListener("click", () => {
    if (playing) pause();
    else {
      if (step === duration) step = 0;
      playing = true;
      previous = null;
      accumulator = 0;
    }
    drawSoon();
  });

  range.addEventListener("input", () => {
    pause();
    step = range.valueAsNumber;
    drawSoon();
  });

  get("end").addEventListener("click", () => {
    pause();
    step = duration;
    drawSoon();
  });

  for (const option of options) {
    option.addEventListener("click", () => {
      power = Number(option.dataset.power);
      pair.setLight(power);
      for (const item of options) item.setAttribute("aria-pressed", String(option === item));
      set(get("right-sky"), option === options[1] ? "Same light" : option.textContent);
      previous = null;
      drawSoon();
    });
  }

  get("new").addEventListener("click", async () => {
    pause();
    index = (index + 1) % starts.length;
    try {
      const next = await TwoSkies.start(instance, laws, starts[index], power);
      pair.close();
      pair = next;
      step = 0;
      zoom(null);
    } catch (error) {
      stopped = true;
      failed(error);
    }
  });

  window.addEventListener("resize", () => drawSoon());
  reduced.addEventListener("change", () => drawSoon());
  document.addEventListener("visibilitychange", () => {
    previous = null;
    drawSoon();
  });
  get("loading").hidden = true;
  get("controls").hidden = false;
  get("new").disabled = false;
  range.max = String(duration);
  drawSoon();
}

open().catch(failed);
