"""Numeric check of cursor_path_v2: G2 at every spline knot, zero velocity and acceleration at both ends,
no speed jumps, duration caps, exact landing."""
import math, random
import cursor_path_v2 as cp
rng = random.Random(7)
worst = dict(k=0.0, tan=0.0, v_end=0.0, a_end=0.0, dv=0.0, plain=0.0, fl=0.0, miss=0.0, kmax=0.0)
n = 0
for style in ("arc", "loop", "infinity"):
    for d in (30, 120, 360, 500, 800, 1100, 1500, 2100):
        for _ in range(12):
            ang = rng.uniform(0, 2 * math.pi); a = (1000.0, 600.0); b = (a[0] + d * math.cos(ang), a[1] + d * math.sin(ang))
            p = cp.plan(a, b, style, rng); n += 1; T = p.duration; sp = p.spline
            if p.style == "arc": worst["plain"] = max(worst["plain"], T)
            else: worst["fl"] = max(worst["fl"], T)
            worst["miss"] = max(worst["miss"], math.dist(p.at(T), b), math.dist(p.at(T + 1), b), math.dist(p.at(0), a))
            for k in range(1, sp.spans):                      # interior knots = the only joins
                e = 1e-6
                k0, k1 = sp.curvature(k - e), sp.curvature(k + e)
                t0, t1 = sp.d1(k - e), sp.d1(k + e)
                if math.hypot(*t0) > 1e-3:
                    worst["k"] = max(worst["k"], abs(k1 - k0))
                    worst["tan"] = max(worst["tan"], abs(math.atan2(t0[0] * t1[1] - t0[1] * t1[0], t0[0] * t1[0] + t0[1] * t1[1])))
            for i in range(0, 400):
                worst["kmax"] = max(worst["kmax"], abs(sp.curvature(0.02 + (sp.spans - 0.04) * i / 399)))
            N = 4000; h = T / N                                # fine time grid
            pos = [p.at(i * h) for i in range(N + 1)]
            v = [math.dist(pos[i], pos[i + 1]) / h for i in range(N)]
            vmax = max(v)
            acc = [(v[i + 1] - v[i]) / h for i in range(N - 1)]
            amax = max(abs(x) for x in acc)
            worst["v_end"] = max(worst["v_end"], v[0] / vmax, v[-1] / vmax)          # speed within T/4000 of the ends
            worst["a_end"] = max(worst["a_end"], abs(acc[0]) / amax, abs(acc[-1]) / amax)
            dvp = max(abs(v[i + 1] - v[i]) for i in range(N - 1)) / vmax
            worst["dv"] = max(worst["dv"], dvp); worst["dv_" + p.style] = max(worst.get("dv_" + p.style, 0), dvp)
            if p.style != "arc": worst["rmin"] = min(worst.get("rmin", 1e9), min(1 / max(1e-9, abs(sp.curvature(0.02 + (sp.spans - 0.04) * i / 1999))) for i in range(2000)))
print(f"{n} paths")
print(f"curvature jump at knots      max {worst['k']:.2e} 1/px   (G2)")
print(f"tangent turn at knots        max {math.degrees(worst['tan']):.2e} deg (G1)")
print(f"tightest radius in a flourish {worst['rmin']:.1f} px")
print(f"speed at T/4000 from the ends  max {worst['v_end'] * 100:.4f} % of peak speed")
print(f"accel at T/4000 from the ends  max {worst['a_end'] * 100:.3f} % of peak accel")
print(f"largest speed step per T/4000  {worst['dv'] * 100:.3f} % of peak speed (a jump would be orders larger)")
print(f"longest plain move {worst['plain']:.3f} s (cap 0.6), longest flourish {worst['fl']:.3f} s (cap 1.2)")
print(f"landing error max {worst['miss']:.2e} px")
print({k: round(v * 100, 3) for k, v in worst.items() if k.startswith("dv_")})
assert worst["k"] < 1e-4 and worst["tan"] < 1e-4 and worst["plain"] <= 0.6 and worst["fl"] <= 1.2 and worst["miss"] < 1e-9
assert worst["v_end"] < 1e-4 and worst["a_end"] < 0.01 and worst["dv"] < 0.005 and worst["rmin"] > 15
st = [cp.choose_style(random.Random(1), i) for i in range(4000)]; r = random.Random(1); st = [cp.choose_style(r, i) for i in range(4000)]
print("flourish share:", round(1 - st.count("arc") / len(st), 3), "adjacent flourishes:", any(st[i] != "arc" and st[i + 1] != "arc" for i in range(len(st) - 1)))
print({k: round(v * 100, 3) for k, v in worst.items() if k.startswith("dv_")})
