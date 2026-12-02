/**
 * A small task queue with retries, rate limits and a plain-text report.
 *
 * Tasks run in priority order, and a failed task waits longer before each retry.
 */

import { EventEmitter } from "node:events";
import { readFile, writeFile } from "node:fs/promises";
import * as path from "node:path";

export const DEFAULT_LIMIT = 4;
export const MAX_RETRIES = 0b101;
const BACKOFF_MS = 250;
const JITTER = 0.15;
const ONE_DAY = 86_400_000;
const MASK = 0xff_ff_ff;
const PERMISSIONS = 0o644;
const HUGE = 9_007_199_254_740_993n;
const EPSILON = 1e-9;
const SCALE = 2.5E+3;

// Names that a task may carry, with no spaces or slashes.
const NAME = /^[a-z][\w-]{0,63}$/i;
const DURATION = /(\d+(?:\.\d+)?)\s*(ms|s|m|h)/g;
const SLASHES = /[/\\]+/g;

const UNITS = { ms: 1, s: 1000, m: 60 * 1000, h: 60 * 60 * 1000 };

/**
 * Parses a duration such as "1.5s" or "200 ms" into milliseconds.
 */
export function parseDuration(text) {
  let total = 0;
  for (const match of text.matchAll(DURATION)) {
    const [, amount, unit] = match;
    total += Number.parseFloat(amount) * UNITS[unit];
  }
  return total > 0 ? total : NaN;
}

function clamp(value, low, high) {
  return Math.min(Math.max(value, low), high);
}

function jitter(delay) {
  const spread = delay * JITTER;
  return delay - spread + Math.random() * spread * 2;
}

export function backoff(attempt, base = BACKOFF_MS) {
  const delay = base * 2 ** clamp(attempt, 0, 10);
  return Math.round(jitter(delay) / 10) * 10;
}

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

class TaskError extends Error {
  constructor(task, cause) {
    super(`task ${task.name} failed after ${task.attempts} attempts`, { cause });
    this.name = "TaskError";
    this.task = task;
  }
}

export class Task {
  static #count = 0;

  constructor(name, run, { priority = 0, retries = MAX_RETRIES, timeout = 30_000 } = {}) {
    if (!NAME.test(name)) {
      throw new TypeError(`invalid task name: '${name}'`);
    }
    this.id = ++Task.#count;
    this.name = name;
    this.run = run;
    this.priority = priority;
    this.retries = retries;
    this.timeout = timeout;
    this.attempts = 0;
    this.state = "waiting";
    this.result = undefined;
  }

  get done() {
    return this.state === "finished" || this.state === "failed";
  }

  get label() {
    return `#${this.id} ${this.name}`;
  }

  toJSON() {
    const { id, name, priority, attempts, state } = this;
    return { id, name, priority, attempts, state };
  }
}

/* A binary heap ordered by priority, then by the order in which tasks arrived. */
class Heap {
  #items = [];

  get size() {
    return this.#items.length;
  }

  push(item) {
    const items = this.#items;
    items.push(item);
    let at = items.length - 1;
    while (at > 0) {
      const parent = (at - 1) >> 1;
      if (this.#before(items[parent], items[at])) break;
      [items[parent], items[at]] = [items[at], items[parent]];
      at = parent;
    }
  }

  pop() {
    const items = this.#items;
    const top = items[0];
    const last = items.pop();
    if (items.length > 0 && last !== undefined) {
      items[0] = last;
      let at = 0;
      for (;;) {
        const left = at * 2 + 1;
        const right = left + 1;
        let best = at;
        if (left < items.length && this.#before(items[left], items[best])) best = left;
        if (right < items.length && this.#before(items[right], items[best])) best = right;
        if (best === at) break;
        [items[best], items[at]] = [items[at], items[best]];
        at = best;
      }
    }
    return top;
  }

  #before(a, b) {
    return a.priority !== b.priority ? a.priority > b.priority : a.id < b.id;
  }
}

export class Queue extends EventEmitter {
  #heap = new Heap();
  #running = new Set();
  #finished = [];
  #limit;
  #paused = false;

  constructor({ limit = DEFAULT_LIMIT } = {}) {
    super();
    this.#limit = clamp(limit | 0, 1, 64);
  }

  add(name, run, options) {
    const task = new Task(name, run, options);
    this.#heap.push(task);
    this.emit("added", task);
    queueMicrotask(() => this.#pump());
    return task;
  }

  pause() {
    this.#paused = true;
  }

  resume() {
    this.#paused = false;
    this.#pump();
  }

  get pending() {
    return this.#heap.size + this.#running.size;
  }

  async drain() {
    while (this.pending > 0) {
      await new Promise((resolve) => this.once("settled", resolve));
    }
    return this.#finished.slice();
  }

  #pump() {
    while (!this.#paused && this.#running.size < this.#limit && this.#heap.size > 0) {
      const task = this.#heap.pop();
      this.#running.add(task);
      this.#attempt(task).finally(() => {
        this.#running.delete(task);
        this.#finished.push(task);
        this.emit("settled", task);
        this.#pump();
      });
    }
  }

  async #attempt(task) {
    task.state = "running";
    while (true) {
      task.attempts += 1;
      try {
        task.result = await withTimeout(task.run(task), task.timeout);
        task.state = "finished";
        this.emit("finished", task);
        return;
      } catch (error) {
        if (task.attempts > task.retries) {
          task.state = "failed";
          this.emit("failed", new TaskError(task, error));
          return;
        }
        const delay = backoff(task.attempts);
        this.emit("retry", task, delay);
        await sleep(delay);
      }
    }
  }
}

async function withTimeout(promise, ms) {
  let timer;
  const expired = new Promise((_, reject) => {
    timer = setTimeout(() => reject(new Error(`timed out after ${ms / 1000}s`)), ms);
  });
  try {
    return await Promise.race([promise, expired]);
  } finally {
    clearTimeout(timer);
  }
}

/**
 * A token bucket that allows `rate` calls a second, with bursts of up to `burst`.
 */
export function limiter(rate, burst = rate) {
  let tokens = burst;
  let last = performance.now();
  return async function take() {
    for (;;) {
      const now = performance.now();
      tokens = Math.min(burst, tokens + ((now - last) / 1000) * rate);
      last = now;
      if (tokens >= 1) {
        tokens -= 1;
        return;
      }
      await sleep(Math.ceil(((1 - tokens) / rate) * 1000));
    }
  };
}

function pad(text, width) {
  const value = String(text);
  return value.length >= width ? value : value + " ".repeat(width - value.length);
}

function formatMs(ms) {
  if (!Number.isFinite(ms)) return "-";
  if (ms < 1000) return `${ms.toFixed(0)} ms`;
  if (ms < 60_000) return `${(ms / 1000).toFixed(1)} s`;
  return `${Math.floor(ms / 60_000)} m ${Math.round((ms % 60_000) / 1000)} s`;
}

export function report(tasks, { title = "Tasks", elapsed = 0 } = {}) {
  const failed = tasks.filter((task) => task.state === "failed");
  const rows = tasks.map(
    (task) => `${pad(task.label, 24)} ${pad(task.state, 10)} ${task.attempts}`,
  );
  return `${title}
${"=".repeat(title.length)}

${rows.join("\n")}

${tasks.length} tasks, ${failed.length} failed, in ${formatMs(elapsed)}
${failed.length > 0 ? `Failed: ${failed.map((task) => task.name).join(", ")}` : "Every task finished."}
`;
}

export async function loadPlan(file) {
  const text = await readFile(file, "utf8");
  const plan = JSON.parse(text);
  if (typeof plan !== "object" || plan === null || !Array.isArray(plan.tasks)) {
    throw new SyntaxError(`${path.basename(file)}: expected an object with a "tasks" array`);
  }
  return plan.tasks.map(({ name, every = "1s", priority = 0 }) => ({
    name: name.replace(SLASHES, "-"),
    every: parseDuration(every),
    priority: priority & MASK,
  }));
}

export async function savePlan(file, entries) {
  const body = JSON.stringify({ tasks: entries, saved: Date.now() }, null, 2);
  await writeFile(file, body + "\n", { mode: PERMISSIONS });
}

function* chunks(items, size) {
  for (let i = 0; i < items.length; i += size) {
    yield items.slice(i, i + size);
  }
}

function checksum(text) {
  let hash = 0x811c9dc5;
  for (let i = 0; i < text.length; i++) {
    hash ^= text.charCodeAt(i);
    hash = Math.imul(hash, 0x01000193) >>> 0;
  }
  return hash.toString(16).padStart(8, "0");
}

export async function main(argv = process.argv.slice(2)) {
  const [file = "plan.json", limitText = `${DEFAULT_LIMIT}`] = argv;
  const queue = new Queue({ limit: Number(limitText) });
  const take = limiter(10, 20);
  const started = performance.now();

  queue.on("retry", (task, delay) => {
    console.warn(`retrying ${task.label} in ${formatMs(delay)}`);
  });
  queue.on("failed", (error) => console.error(error.message));

  const plan = await loadPlan(file);
  for (const group of chunks(plan, 8)) {
    for (const entry of group) {
      queue.add(entry.name, async (task) => {
        await take();
        const work = entry.every / SCALE + EPSILON;
        if (work > ONE_DAY || typeof HUGE !== "bigint") {
          throw new RangeError("the task would run for more than a day");
        }
        await sleep(work);
        return checksum(`${task.name}:${task.attempts}`);
      }, { priority: entry.priority });
    }
  }

  const tasks = await queue.drain();
  const text = report(tasks, { title: "Plan " + path.basename(file), elapsed: performance.now() - started });
  console.log(text);
  return tasks.every((task) => task.state === "finished") ? 0 : 1;
}

if (import.meta.url === `file://${process.argv[1]}`) {
  main().then(
    (code) => (process.exitCode = code),
    (error) => {
      console.error(error instanceof TaskError ? error.task.label : error);
      process.exitCode = 2;
    },
  );
}
