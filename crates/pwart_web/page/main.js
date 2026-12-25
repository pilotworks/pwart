import init, { App } from "./pkg/pwart_web.js";

const $ = (id) => document.getElementById(id);
const canvas = $("canvas");
const log = (text) => { $("log").textContent += text + "\n"; };

const nextFrame = () => new Promise(requestAnimationFrame);

let app;
let scroll = null; // null while a scene is shown

function resize() {
  const { width, height } = canvas.getBoundingClientRect();
  canvas.width = Math.round(width * devicePixelRatio);
  canvas.height = Math.round(height * devicePixelRatio);
}

async function draw() {
  if (app.is_lost()) await restart();
  if (scroll === null) app.draw_scene(Number($("scene").value));
  else scroll = app.draw_page(scroll);
}

// Everything on the GPU is gone, but the scenes and the page are not. Several callers can
// notice at the same time, and must not all begin again.
let restarting = null;
function restart() {
  restarting ??= App.create(canvas).then((next) => {
    app = next;
    window.pwart.app = next;
    restarting = null;
    log("The GPU was lost. Started again.");
  });
  return restarting;
}

// At the scale of the reference images, and at one where nothing falls on whole pixels.
async function compare() {
  const failures = [];
  const names = App.scenes();
  let worst = 0;
  for (const scale of [1, 1.5]) {
    for (const [index, name] of names.entries()) {
      const [channel, outliers] = await app.compare_scene(index, scale);
      worst = Math.max(worst, channel);
      if (outliers > 0) failures.push(`${name} at ${scale}x: ${outliers} pixels, up to ${channel}`);
      $("log").textContent = `${name} at ${scale}x`;
      await nextFrame();
    }
  }
  const complaints = app.take_complaints();
  $("log").textContent = "";
  log(`${names.length} scenes at 2 sizes, largest difference ${worst} of 255`);
  log(`more than allowed: ${failures.length ? "\n" + failures.join("\n") : "none"}`);
  log(`complaints of WebGPU: ${complaints.length ? "\n" + complaints.join("\n") : "none"}`);
  return { worst, failures, complaints };
}

async function measure(seconds = 5) {
  scroll = 0;
  const work = [], gaps = [];
  let last = await nextFrame();
  const end = last + seconds * 1000;
  while (last < end) {
    const before = performance.now();
    scroll = app.draw_page(scroll + 40);
    work.push(performance.now() - before);
    const now = await nextFrame();
    gaps.push(now - last);
    last = now;
  }
  const at = (list, share) => [...list].sort((a, b) => a - b)[Math.floor((list.length - 1) * share)].toFixed(2);
  const row = (list) => `median ${at(list, 0.5)} ms, 99% ${at(list, 0.99)} ms, worst ${at(list, 1)} ms`;
  const text = `${canvas.width} x ${canvas.height}, ${gaps.length} frames\n`
    + `between frames: ${row(gaps)}\nCPU per frame: ${row(work)}`;
  log(text);
  return text;
}

async function throughput(frames = 200) {
  await app.scroll_offscreen(5); // the first ones make masks and tiles
  const before = performance.now();
  await app.scroll_offscreen(frames);
  return `${((performance.now() - before) / frames).toFixed(2)} ms per frame, CPU and GPU, not shown`;
}

async function start() {
  if (!navigator.gpu) throw new Error("this browser has no WebGPU");
  await init();
  resize();
  app = await App.create(canvas);
  $("gpu").textContent = app.gpu();
  App.scenes().forEach((name, index) => $("scene").add(new Option(name, index)));
  $("scene").value = App.scenes().indexOf("card");
  $("scene").onchange = () => { scroll = null; draw(); };
  $("page").onclick = () => { scroll = 0; draw(); };
  $("compare").onclick = compare;
  $("scroll").onclick = () => measure();
  canvas.addEventListener("wheel", (event) => {
    if (scroll === null) return;
    event.preventDefault();
    scroll += event.deltaY * devicePixelRatio;
    requestAnimationFrame(draw);
  }, { passive: false });
  new ResizeObserver(() => { resize(); draw(); }).observe(canvas);
  draw();
  // For tests that control the browser.
  window.pwart = { app, App, compare, measure, throughput, draw };
}

start().catch((error) => log(String(error)));
