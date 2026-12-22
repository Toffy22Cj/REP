#!/usr/bin/env python3
"""
Auditoría comparativa reproducible: REP Java (Spring Boot) vs REP Rust (Axum).
- Pinea el servidor bajo prueba a 2 núcleos (taskset -c 0,1) simulando concurrencia de Intel Celeron 2-core.
- Mide arranque en frío/caliente, RAM (VmRSS, VmHWM, PSS vs RAM total del host),
  CPU promedio/pico, I/O de disco y BD, tamaño de artefactos, latencia (P50/P95/P99),
  RPS, estabilidad y tasa de errores en concurrencias 1, 10, 25 y 50.
"""

import concurrent.futures
import http.client
import json
import math
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

CLK_TCK = os.sysconf("SC_CLK_TCK")
PORT = 18080
JWT_SECRET = "bench-secret-key-with-more-than-64-bytes-for-hs512-parity-0123456789abcdef"
STATIC_DIR = "/home/carlos/Proyectos/REP/static"
RUST_BIN = "/home/carlos/Proyectos/REP/target/release/rep-server"
JAVA_JAR = "/tmp/rep-java-bench/target/main-1.0.0.jar"


def read_host_mem_mb():
    info = {}
    with open("/proc/meminfo") as f:
        for line in f:
            k, v = line.split(":", 1)
            info[k.strip()] = int(v.strip().split()[0]) / 1024.0
    total = info.get("MemTotal", 0.0)
    avail = info.get("MemAvailable", 0.0)
    return {"total_mb": round(total, 1), "used_mb": round(total - avail, 1)}


def read_proc_mem(pid):
    rss_kb = hwm_kb = vmsize_kb = threads = 0
    try:
        with open(f"/proc/{pid}/status") as f:
            for line in f:
                if line.startswith("VmRSS:"):
                    rss_kb = int(line.split()[1])
                elif line.startswith("VmHWM:"):
                    hwm_kb = int(line.split()[1])
                elif line.startswith("VmSize:"):
                    vmsize_kb = int(line.split()[1])
                elif line.startswith("Threads:"):
                    threads = int(line.split()[1])
    except OSError:
        return None
    pss_kb = 0
    try:
        with open(f"/proc/{pid}/smaps_rollup") as f:
            for line in f:
                if line.startswith("Pss:"):
                    pss_kb = int(line.split()[1])
                    break
    except OSError:
        pss_kb = rss_kb
    return {
        "rss_mb": round(rss_kb / 1024.0, 2),
        "hwm_mb": round(hwm_kb / 1024.0, 2),
        "pss_mb": round(pss_kb / 1024.0, 2),
        "vmsize_mb": round(vmsize_kb / 1024.0, 2),
        "threads": threads,
    }


def read_proc_cpu_ticks(pid):
    try:
        with open(f"/proc/{pid}/stat") as f:
            data = f.read()
        rparen = data.rfind(")")
        fields = data[rparen + 2 :].split()
        utime = int(fields[11])
        stime = int(fields[12])
        return utime + stime
    except OSError:
        return None


def read_proc_io(pid):
    out = {}
    try:
        with open(f"/proc/{pid}/io") as f:
            for line in f:
                k, v = line.split(":", 1)
                out[k.strip()] = int(v.strip())
    except OSError:
        pass
    return out


def dir_size_bytes(path: Path):
    total = 0
    if not path.exists():
        return 0
    for p in path.rglob("*"):
        if p.is_file():
            total += p.stat().st_size
    return total


class ResourceSampler:
    def __init__(self, pid, interval=0.2):
        self.pid = pid
        self.interval = interval
        self.stop_ev = threading.Event()
        self.samples = []
        self.thread = threading.Thread(target=self._run, daemon=True)

    def start(self):
        self.thread.start()

    def stop(self):
        self.stop_ev.set()
        self.thread.join(timeout=2.0)

    def _run(self):
        prev_ticks = read_proc_cpu_ticks(self.pid)
        prev_t = time.monotonic()
        while not self.stop_ev.is_set():
            time.sleep(self.interval)
            now_t = time.monotonic()
            ticks = read_proc_cpu_ticks(self.pid)
            mem = read_proc_mem(self.pid)
            if ticks is None or mem is None or prev_ticks is None:
                continue
            dt = now_t - prev_t
            if dt > 0:
                cpu_cores_pct = ((ticks - prev_ticks) / CLK_TCK) / dt * 100.0
                self.samples.append(
                    {
                        "cpu_pct_1core": cpu_cores_pct,
                        "rss_mb": mem["rss_mb"],
                        "pss_mb": mem["pss_mb"],
                        "threads": mem["threads"],
                    }
                )
            prev_ticks = ticks
            prev_t = now_t

    def summary(self):
        if not self.samples:
            return {
                "cpu_avg_1core_pct": 0.0,
                "cpu_max_1core_pct": 0.0,
                "cpu_avg_2core_pct": 0.0,
                "cpu_max_2core_pct": 0.0,
                "rss_avg_mb": 0.0,
                "rss_max_mb": 0.0,
                "pss_max_mb": 0.0,
                "threads_max": 0,
            }
        cpus = [s["cpu_pct_1core"] for s in self.samples]
        rss = [s["rss_mb"] for s in self.samples]
        pss = [s["pss_mb"] for s in self.samples]
        th = [s["threads"] for s in self.samples]
        avg_c = sum(cpus) / len(cpus)
        max_c = max(cpus)
        return {
            "cpu_avg_1core_pct": round(avg_c, 2),
            "cpu_max_1core_pct": round(max_c, 2),
            "cpu_avg_2core_pct": round(avg_c / 2.0, 2),
            "cpu_max_2core_pct": round(max_c / 2.0, 2),
            "rss_avg_mb": round(sum(rss) / len(rss), 2),
            "rss_max_mb": round(max(rss), 2),
            "pss_max_mb": round(max(pss), 2),
            "threads_max": max(th),
        }


def percentile(sorted_vals, pct):
    if not sorted_vals:
        return 0.0
    idx = min(len(sorted_vals) - 1, max(0, int(math.ceil(len(sorted_vals) * pct / 100.0)) - 1))
    return sorted_vals[idx]


def http_json(method, path, body=None, token=None):
    conn = http.client.HTTPConnection("127.0.0.1", PORT, timeout=15)
    headers = {"Accept": "application/json"}
    payload = None
    if body is not None:
        headers["Content-Type"] = "application/json"
        payload = json.dumps(body).encode("utf-8")
    if token:
        headers["Authorization"] = f"Bearer {token}"
    conn.request(method, path, body=payload, headers=headers)
    resp = conn.getresponse()
    raw = resp.read()
    conn.close()
    return resp.status, json.loads(raw.decode("utf-8")) if raw else None


def start_server(kind, rep_home: Path, log_file: Path):
    env = os.environ.copy()
    env.update(
        {
            "REP_HOME": str(rep_home),
            "STORAGE_DIR": str(rep_home / "archivos"),
            "SERVER_PORT": str(PORT),
            "JWT_SECRET": JWT_SECRET,
            "ADMIN_INITIAL_PASSWORD": "BenchAdmin123",
            "SEED_DEMO": "true",
            "REP_DESCUBRIMIENTO": "false",
            "REP_MDNS": "false",
            "REP_HOTSPOT": "false",
            "LOGIN_MAX_INTENTOS": "100000",
            "API_RATE_LIMIT_PER_MIN": "1000000",
            "APP_SECURITY_RATE_LIMIT_API_PER_MINUTE": "1000000",
        }
    )
    if kind == "rust":
        env["REP_PROFILE"] = "local"
        env["STATIC_DIR"] = STATIC_DIR
        env["RUST_LOG"] = "warn"
        cmd = ["taskset", "-c", "0,1", RUST_BIN]
    else:
        env["SPRING_PROFILES_ACTIVE"] = "local"
        cmd = [
            "taskset",
            "-c",
            "0,1",
            "java",
            "-Djava.awt.headless=true",
            f"-Drep.home={rep_home}",
            "-Dlogging.level.root=WARN",
            "-Dlogging.level.com.rep=WARN",
            "-jar",
            JAVA_JAR,
        ]

    lf = open(log_file, "wb")
    t0 = time.perf_counter()
    proc = subprocess.Popen(cmd, env=env, stdout=lf, stderr=subprocess.STDOUT)

    # Esperar hasta que /actuator/health responda 200
    deadline = t0 + 60.0
    ready_ms = None
    while time.perf_counter() < deadline:
        if proc.poll() is not None:
            lf.close()
            raise RuntimeError(f"{kind} terminó prematuramente con código {proc.returncode}")
        try:
            conn = http.client.HTTPConnection("127.0.0.1", PORT, timeout=1.0)
            conn.request("GET", "/actuator/health")
            resp = conn.getresponse()
            resp.read()
            conn.close()
            if resp.status == 200:
                ready_ms = (time.perf_counter() - t0) * 1000.0
                break
        except OSError:
            pass
        time.sleep(0.005)

    if ready_ms is None:
        stop_server(proc)
        lf.close()
        raise RuntimeError(f"{kind} no respondió en 60s")
    return proc, lf, round(ready_ms, 2)


def stop_server(proc):
    if proc.poll() is None:
        proc.send_signal(signal.SIGTERM)
        try:
            proc.wait(timeout=10)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()


def run_load_scenario(pid, concurrency, duration_s, request_fn_factory, warmup_reqs=40):
    # Warmup (especialmente importante para JIT de JVM)
    wfn = request_fn_factory(0)
    wconn = http.client.HTTPConnection("127.0.0.1", PORT, timeout=15)
    for i in range(warmup_reqs):
        try:
            method, path, headers, body = wfn(i)
            wconn.request(method, path, body=body, headers=headers)
            r = wconn.getresponse()
            r.read()
        except Exception:
            wconn.close()
            wconn = http.client.HTTPConnection("127.0.0.1", PORT, timeout=15)
    wconn.close()

    sampler = ResourceSampler(pid, interval=0.15)
    io_before = read_proc_io(pid)
    host_before = read_host_mem_mb()

    stop_at = time.monotonic() + duration_s
    latencies_ms = []
    ok_count = 0
    err_count = 0
    status_counts = {}
    lock = threading.Lock()

    def worker(wid):
        nonlocal ok_count, err_count
        req_fn = request_fn_factory(wid)
        local_lats = []
        local_ok = 0
        local_err = 0
        local_codes = {}
        conn = http.client.HTTPConnection("127.0.0.1", PORT, timeout=20)
        idx = 0
        while time.monotonic() < stop_at:
            method, path, headers, body = req_fn(idx)
            idx += 1
            t0 = time.perf_counter_ns()
            try:
                conn.request(method, path, body=body, headers=headers)
                resp = conn.getresponse()
                resp.read()
                dt_ms = (time.perf_counter_ns() - t0) / 1_000_000.0
                local_lats.append(dt_ms)
                local_codes[resp.status] = local_codes.get(resp.status, 0) + 1
                if resp.status == 200:
                    local_ok += 1
                else:
                    local_err += 1
            except Exception:
                dt_ms = (time.perf_counter_ns() - t0) / 1_000_000.0
                local_lats.append(dt_ms)
                local_err += 1
                local_codes[0] = local_codes.get(0, 0) + 1
                try:
                    conn.close()
                except Exception:
                    pass
                conn = http.client.HTTPConnection("127.0.0.1", PORT, timeout=20)
        try:
            conn.close()
        except Exception:
            pass
        with lock:
            latencies_ms.extend(local_lats)
            ok_count += local_ok
            err_count += local_err
            for k, v in local_codes.items():
                status_counts[k] = status_counts.get(k, 0) + v

    sampler.start()
    t_start = time.monotonic()
    with concurrent.futures.ThreadPoolExecutor(max_workers=concurrency) as ex:
        futs = [ex.submit(worker, i) for i in range(concurrency)]
        for f in futs:
            f.result()
    elapsed = time.monotonic() - t_start
    sampler.stop()

    io_after = read_proc_io(pid)
    host_after = read_host_mem_mb()

    latencies_ms.sort()
    total = ok_count + err_count
    rps = total / elapsed if elapsed > 0 else 0.0
    io_delta = {
        k: io_after.get(k, 0) - io_before.get(k, 0)
        for k in ("rchar", "wchar", "read_bytes", "write_bytes", "syscr", "syscw")
    }

    return {
        "concurrency": concurrency,
        "duration_s": round(elapsed, 2),
        "total_requests": total,
        "ok": ok_count,
        "errors": err_count,
        "error_rate_pct": round((err_count / total * 100.0) if total else 0.0, 3),
        "status_counts": status_counts,
        "rps": round(rps, 2),
        "latency_ms": {
            "avg": round(sum(latencies_ms) / len(latencies_ms), 3) if latencies_ms else 0.0,
            "p50": round(percentile(latencies_ms, 50), 3),
            "p95": round(percentile(latencies_ms, 95), 3),
            "p99": round(percentile(latencies_ms, 99), 3),
            "max": round(latencies_ms[-1], 3) if latencies_ms else 0.0,
        },
        "resources": sampler.summary(),
        "io_delta": io_delta,
        "host_mem_mb": host_after,
        "host_mem_before_mb": host_before,
    }


def benchmark_impl(kind):
    print(f"\n=== Benchmarking {kind.upper()} ===", flush=True)
    tmp_root = Path(tempfile.mkdtemp(prefix=f"rep-bench-{kind}-"))
    rep_home = tmp_root / "rep_home"
    rep_home.mkdir(parents=True, exist_ok=True)
    log_file = tmp_root / f"{kind}.log"

    results = {"impl": kind, "host_before_start": read_host_mem_mb()}

    # 1. Arranque en frío (BD vacía + migración + seed demo)
    proc, lf, cold_ms = start_server(kind, rep_home, log_file)
    time.sleep(2.0)
    mem_after_cold = read_proc_mem(proc.pid)
    stop_server(proc)
    lf.close()

    # 2. Dos arranques en caliente (BD ya poblada)
    warm_times = []
    for run in range(2):
        proc, lf, w_ms = start_server(kind, rep_home, log_file)
        warm_times.append(w_ms)
        if run == 0:
            stop_server(proc)
            lf.close()

    # Mantener el segundo arranque caliente activo para medir reposo y carga
    time.sleep(3.0)
    idle_mem = read_proc_mem(proc.pid)
    idle_host_mem = read_host_mem_mb()
    db_size_before = dir_size_bytes(rep_home / "datos")
    io_start = read_proc_io(proc.pid)

    results["startup_ms"] = {
        "cold_with_seed": cold_ms,
        "warm_runs": warm_times,
        "warm_avg": round(sum(warm_times) / len(warm_times), 2),
    }
    results["idle"] = {
        "proc_mem": idle_mem,
        "host_mem": idle_host_mem,
        "mem_after_cold_seed": mem_after_cold,
        "db_dir_bytes": db_size_before,
    }

    try:
        # Obtener tokens y IDs reales del escenario demo
        st_e, login_est = http_json(
            "POST", "/api/auth/login", {"identificacion": "1098765433", "password": "Demo12345"}
        )
        assert st_e == 200, f"login estudiante falló: {st_e}"
        est_tok = login_est["token"]
        est_id = login_est["usuario"]["id"]

        st_p, login_prof = http_json(
            "POST", "/api/auth/login", {"identificacion": "1020304050", "password": "Demo12345"}
        )
        assert st_p == 200, f"login profesor falló: {st_p}"
        prof_tok = login_prof["token"]

        _, asigs = http_json("GET", "/api/profesor/asignaciones", token=prof_tok)
        mate10 = next(a for a in asigs if a["materia"] == "Matemáticas" and a["curso"] == "10-A")
        curso_id = mate10["cursoId"]
        materia_id = mate10["materiaId"]

        _, acts = http_json("GET", "/api/actividades", token=prof_tok)
        quiz_id = next(a["id"] for a in acts if a["titulo"] == "Quiz: Derivadas")

        scenarios = {}

        # Escenario 1: Lectura ligera pública (/api/public/cursos)
        def public_cursos_factory(_wid):
            hdrs = {"Accept": "application/json"}
            return lambda _i: ("GET", "/api/public/cursos", hdrs, None)

        for conc in (1, 10, 25, 50):
            print(f"  [{kind}] public_cursos c={conc}", flush=True)
            scenarios[f"public_cursos_c{conc}"] = run_load_scenario(
                proc.pid, conc, 6.0, public_cursos_factory, warmup_reqs=40 if conc == 1 else 10
            )

        # Escenario 2: Boletín Decreto 1290 (JWT + JOINs + agregaciones + ponderación)
        def boletin_factory(_wid):
            hdrs = {"Accept": "application/json", "Authorization": f"Bearer {est_tok}"}
            path = f"/api/estudiante/{est_id}/notas"
            return lambda _i: ("GET", path, hdrs, None)

        for conc in (1, 10, 25, 50):
            print(f"  [{kind}] boletin_decreto1290 c={conc}", flush=True)
            scenarios[f"boletin_c{conc}"] = run_load_scenario(
                proc.pid, conc, 6.0, boletin_factory, warmup_reqs=30 if conc == 1 else 10
            )

        # Escenario 3: Carga mixta realista (multi-usuario simultáneo)
        mixed_reqs = [
            ("GET", f"/api/estudiante/{est_id}/notas", {"Authorization": f"Bearer {est_tok}"}, None),
            ("GET", f"/api/estudiante/{est_id}/notas", {"Authorization": f"Bearer {est_tok}"}, None),
            ("GET", f"/api/estudiante/{est_id}/notas", {"Authorization": f"Bearer {est_tok}"}, None),
            ("GET", f"/api/profesor/notas?cursoId={curso_id}&materiaId={materia_id}", {"Authorization": f"Bearer {prof_tok}"}, None),
            ("GET", f"/api/profesor/notas?cursoId={curso_id}&materiaId={materia_id}", {"Authorization": f"Bearer {prof_tok}"}, None),
            ("GET", f"/api/estudiante/{est_id}/horario", {"Authorization": f"Bearer {est_tok}"}, None),
            ("GET", f"/api/estudiante/{est_id}/horario", {"Authorization": f"Bearer {est_tok}"}, None),
            ("GET", f"/api/actividades/{quiz_id}/estadisticas", {"Authorization": f"Bearer {prof_tok}"}, None),
            ("GET", f"/api/actividades/{quiz_id}/estadisticas", {"Authorization": f"Bearer {prof_tok}"}, None),
            ("GET", f"/api/estudiante/{est_id}/notas/pdf", {"Authorization": f"Bearer {est_tok}"}, None),
        ]

        def mixed_factory(wid):
            n = len(mixed_reqs)
            return lambda i: mixed_reqs[(wid + i) % n]

        for conc in (10, 25, 50):
            print(f"  [{kind}] mixed_workload c={conc}", flush=True)
            scenarios[f"mixed_c{conc}"] = run_load_scenario(
                proc.pid, conc, 8.0, mixed_factory, warmup_reqs=20
            )

        # Escenario 4: Exportación pesada (PDF y Excel XLSX)
        def pdf_factory(_wid):
            hdrs = {"Authorization": f"Bearer {est_tok}"}
            return lambda _i: ("GET", f"/api/estudiante/{est_id}/notas/pdf", hdrs, None)

        def xlsx_factory(_wid):
            hdrs = {"Authorization": f"Bearer {prof_tok}"}
            return lambda _i: (
                "GET",
                f"/api/profesor/notas/export?cursoId={curso_id}&materiaId={materia_id}&formato=xlsx",
                hdrs,
                None,
            )

        for conc in (1, 10):
            print(f"  [{kind}] export_pdf c={conc}", flush=True)
            scenarios[f"export_pdf_c{conc}"] = run_load_scenario(
                proc.pid, conc, 5.0, pdf_factory, warmup_reqs=10
            )
            print(f"  [{kind}] export_xlsx c={conc}", flush=True)
            scenarios[f"export_xlsx_c{conc}"] = run_load_scenario(
                proc.pid, conc, 5.0, xlsx_factory, warmup_reqs=10
            )

        # Escenario 5: Login con BCrypt (CPU-bound, 2 núcleos)
        login_payload = json.dumps({"identificacion": "1098765433", "password": "Demo12345"}).encode()

        def login_factory(_wid):
            hdrs = {"Content-Type": "application/json", "Accept": "application/json"}
            return lambda _i: ("POST", "/api/auth/login", hdrs, login_payload)

        for conc in (1, 10):
            print(f"  [{kind}] login_bcrypt c={conc}", flush=True)
            scenarios[f"login_bcrypt_c{conc}"] = run_load_scenario(
                proc.pid, conc, 5.0, login_factory, warmup_reqs=4
            )

        results["scenarios"] = scenarios
        results["post_load"] = {
            "proc_mem": read_proc_mem(proc.pid),
            "host_mem": read_host_mem_mb(),
            "db_dir_bytes": dir_size_bytes(rep_home / "datos"),
            "io_total_delta": {
                k: read_proc_io(proc.pid).get(k, 0) - io_start.get(k, 0)
                for k in ("rchar", "wchar", "read_bytes", "write_bytes", "syscr", "syscw")
            },
        }
    finally:
        stop_server(proc)
        lf.close()
        shutil.rmtree(tmp_root, ignore_errors=True)

    return results


def main():
    out = {
        "timestamp": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "artifacts": {
            "rust_bin_bytes": os.path.getsize(RUST_BIN),
            "java_jar_bytes": os.path.getsize(JAVA_JAR),
            "static_dir_bytes": dir_size_bytes(Path(STATIC_DIR)),
        },
        "java": benchmark_impl("java"),
        "rust": benchmark_impl("rust"),
    }
    out_path = sys.argv[1] if len(sys.argv) > 1 else "/tmp/rep-benchmark-results.json"
    with open(out_path, "w") as f:
        json.dump(out, f, indent=2)
    print(f"\nResultados guardados en {out_path}", flush=True)


if __name__ == "__main__":
    main()
