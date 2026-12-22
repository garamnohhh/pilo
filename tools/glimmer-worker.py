#!/usr/bin/env python3
"""A pilo worker answered by a local model (Glimmer on muse-inference, OpenAI /v1/chat/completions).

Run it in a pilo-desk pane and register that pane as an agent (runtime ''). Pilo types
"[pilo:task] task #N ..." into the pane; this reads the task, asks the model once and reports
the answer with `pilo done`. No tools, one turn.

The engine is started on the first task when nothing listens on the port, and stopped after
GLIMMER_IDLE seconds without a task - only an engine this worker started.
ponytail: one task at a time, plain completion; tool use and several turns are the next step
"""
import json, os, re, select, subprocess, sys, tempfile, time, urllib.request

URL = os.environ.get("GLIMMER_URL", "http://127.0.0.1:8000")
MODEL = os.environ.get("GLIMMER_MODEL", "glimmer_1_5")
EFFORT = os.environ.get("GLIMMER_EFFORT", "low")
IDLE = int(os.environ.get("GLIMMER_IDLE", "600"))
HOME = os.path.expanduser(os.environ.get("GLIMMER_HOME", "~/local-ai/glimmer"))
SERVE = [os.path.join(HOME, ".venv/bin/muse-inference"), "serve", "--port", URL.rsplit(":", 1)[1]]
SYSTEM = ("You are a pilo worker running on a local model. Answer the task directly and completely, "
          "in the language the user wrote in. No preamble.")

engine = None  # the serve process this worker started
last = time.time()


def say(s):
    print(time.strftime("%H:%M:%S"), s, flush=True)


def up():
    try:
        urllib.request.urlopen(URL + "/v1/models", timeout=3).read()
        return True
    except Exception:
        return False


def ensure_engine():
    global engine
    if up():
        return
    say(f"engine off - starting it ({' '.join(SERVE)})")
    log = open(os.path.join(HOME, "worker-serve.log"), "ab")
    engine = subprocess.Popen(SERVE, cwd=HOME, stdout=log, stderr=log, stdin=subprocess.DEVNULL, start_new_session=True)
    for _ in range(600):
        if up():
            say("engine ready")
            return
        if engine.poll() is not None:
            raise RuntimeError(f"engine exited ({engine.returncode}), see {HOME}/worker-serve.log")
        time.sleep(2)
    raise RuntimeError("engine not ready after 20 min")


def stop_engine():
    global engine
    if engine and engine.poll() is None:
        say(f"idle {IDLE}s - stopping the engine this worker started")
        engine.terminate()
        try:
            engine.wait(30)
        except subprocess.TimeoutExpired:
            engine.kill()
    engine = None


def ask(prompt):
    body = {"model": MODEL, "reasoning_effort": EFFORT,
            "messages": [{"role": "system", "content": SYSTEM}, {"role": "user", "content": prompt}]}
    req = urllib.request.Request(URL + "/v1/chat/completions", json.dumps(body).encode(), {"Content-Type": "application/json"})
    j = json.load(urllib.request.urlopen(req, timeout=1800))
    return j["choices"][0]["message"]["content"].strip(), j.get("usage", {})


def pilo(*args):
    return subprocess.run(["pilo", *args], capture_output=True, text=True)


def handle(n):
    t = json.loads(pilo("task", n).stdout)
    prompt = t["request"]
    if t.get("answer"):
        prompt += "\n\nThe user's answer: " + t["answer"]
    say(f"task #{n}: {t['title'][:60]}")
    pilo("progress", n, "Glimmer 답 쓰는 중")
    try:
        ensure_engine()
        t0 = time.time()
        text, usage = ask(prompt)
        with tempfile.NamedTemporaryFile("w", suffix=".md", delete=False) as f:
            f.write(text or "(빈 답)")
        r = pilo("done", n, "--file", f.name, "--log", f"glimmer {MODEL} effort={EFFORT} {time.time() - t0:.0f}s",
                 "--in", str(usage.get("prompt_tokens", 0)), "--out", str(usage.get("completion_tokens", 0)))
        os.unlink(f.name)
        say(f"task #{n} done ({time.time() - t0:.0f}s) {r.stdout.strip() or r.stderr.strip()}")
    except Exception as e:
        pilo("done", n, f"Glimmer 실패: {e}", "--status", "failed", "--error", type(e).__name__)
        say(f"task #{n} failed: {e}")


def main():
    global last
    say(f"glimmer worker - {URL} {MODEL}, engine stops after {IDLE}s idle (when this worker started it)")
    while True:
        ready, _, _ = select.select([sys.stdin], [], [], 30)
        if not ready:
            if engine and time.time() - last > IDLE:
                stop_engine()
            continue
        line = sys.stdin.readline()
        if not line:
            break
        line = re.sub(r"\x1b\[20[01]~", "", line)
        m = re.search(r"\[pilo:task\].*?#(\d+)", line)
        if m:
            handle(m.group(1))
            last = time.time()
            print("\n" * 3, end="", flush=True)  # the wake line off the bottom rows, so pilo does not press Enter again
    stop_engine()


if __name__ == "__main__":
    main()
