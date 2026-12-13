"""Offline, self-contained performance report. No remote resources or scripts."""

from collections import defaultdict
from datetime import datetime, timezone
from html import escape
import json
from statistics import median

from benchmark import SCOPES

STYLE = """
*{box-sizing:border-box}body{background:#f3f5f7;color:#132943;margin:0;font:15px/1.65 system-ui,sans-serif}
main{max-width:1100px;margin:auto;padding:32px 4%}header,article,section{margin-bottom:20px;border-radius:16px}
header{background:#102943;color:white;padding:28px}h1,h2,p{margin:0 0 8px}h1{font-size:30px}
header small{color:#8ae0d5;letter-spacing:.12em}header p{color:#cbdbea}h2{font-size:19px}
article,section{padding:22px;background:white;border:1px solid #dfe6ed}small,summary{color:#486179}
.grid{display:grid;gap:18px;grid-template-columns:repeat(auto-fit,minmax(min(100%,320px),1fr));margin:18px 0}
figure{margin:0;background:#f6f9fc;border-radius:12px;padding:16px}figcaption{font-weight:600}
svg{display:block;width:100%;overflow:visible}text{font:12px system-ui;fill:#486179}
circle{stroke:white;stroke-width:2}a:focus circle,a:hover circle{stroke:#142842;stroke-width:3}
summary{cursor:pointer;display:flex;gap:12px;align-items:center;flex-wrap:wrap;padding:12px 0}
summary::before{content:"+"}details[open] summary::before{content:"−"}details{border-top:1px solid #dfe6ed}
details:target{background:#fff6d6}strong{margin-left:auto}code,pre{font:13px/1.6 monospace}
pre{white-space:pre-wrap;overflow-wrap:anywhere;background:#f3f5f7;padding:14px}
.bad{color:#b03e29}.ok{color:#006e63}.note{color:#895200}a{color:#12689d}
@media(max-width:540px){main{padding:12px}article,header,section{padding:15px}summary{gap:6px}}
"""


def label(r):
    revision = str(r.get("revision", "unknown"))[:9]
    if r.get("dirty"):
        revision += "+" + r.get("changes_sha256", "?")[:7]
    return escape(revision)


def chart(title, points, color):
    if not points:
        return ""
    ceiling = max(1e-6, max(v for _, v in points))
    coords = [(54 + i * 350 / max(1, len(points) - 1), 134 - 111 * v / ceiling)
              for i, (_, v) in enumerate(points)]
    path = " ".join(f"{x:.2f},{y:.2f}" for x, y in coords)
    nodes = []
    for (x, y), (r, v) in zip(coords, points):
        dot = color if r["status"] == "passed" else "#bf4734"
        tip = f'{label(r)} · {v:.4g}'
        nodes.append(f'<a href="#r{r["id"]}" aria-label="{tip}"><title>{tip}</title>'
                     f'<circle cx="{x}" cy="{y}" r="5" fill="{dot}"/></a>')
    return f"""<figure><figcaption>{title}</figcaption><svg viewBox="0 0 430 162" aria-label="{title}">
    <path d="M54 23H404 M54 78H404 M54 134H404" stroke="#dce5ed"/>
    <text x="0" y="27">{ceiling:.3g}</text><text x="0" y="138">0</text>
    <text x="54" y="157">较早</text><text x="379" y="157">最近</text>
    <polyline points="{path}" fill="none" stroke="{color}" stroke-width="2.5"/>
    {''.join(nodes)}</svg></figure>"""


def detail(r):
    date = datetime.fromtimestamp(r["started_at"], timezone.utc).strftime("%Y-%m-%d %H:%M:%S")
    status = '<b class="ok">通过</b>' if r["status"] == "passed" else '<b class="bad">失败</b>'
    if r.get("inject_delay"):
        status = '<b class="note">延迟对照</b>' + status
    metric = "采样未完成"
    if r.get("pacing"):
        p = r["pacing"]
        metric = f'{p["changed_slots"]} / 240 · P99 {p["p99_slots"]} · 未观测 {len(p["unobserved"])}'
    elif r.get("physical"):
        control = r["physical"]["windows"].get("stall")
        outcome = "未完成" if not control else "通过" if control["expectation_met"] else "失败"
        metric = f'{r["physical"]["missed_slots"]} 次错过刷新 · {r["physical"]["intervals"]} 个间隔 · 延迟对照{outcome}'
    elif r.get("scene"):
        metric = f'{r["scene"]["misses"]} 次超限 · {len(r["scene"]["phases"])} 阶段'
    elif r.get("trials"):
        metric = " / ".join(f'{median(t[k] for t in r["trials"]):.3f}' for k in SCOPES) + " ms"
    raw = escape(json.dumps(r, ensure_ascii=False, indent=2))
    repeats = ""
    for name, window in r.get("physical", {}).get("windows", {}).items():
        for reason in window.get("budget_violations", []):
            repeats += f'<p class="bad">{escape(name)} · {escape(reason)}</p>'
    if r.get("pacing", {}).get("repeats"):
        for item in r["pacing"]["repeats"]:
            timing = item.get("present_return_offset_us")
            extra = f' · 呈现返回相对截止时间 {timing:+} μs' if timing is not None else ""
            repeats += f'<p>时隙 {int(item["slot"])} 仍显示第 {int(item["visible_frame"])} 帧{extra}</p>'
    return f"""<details id="r{r['id']}"><summary>{status} <time>{date}</time>
    <code>{label(r)}</code><strong>{escape(metric)}</strong></summary>{repeats}<pre>{raw}</pre></details>"""


def render(records, analysis):
    groups = defaultdict(list)
    for r in records:
        key = (r.get("workload", "legacy"), r.get("machine", "unknown"),
               str(r.get("lp_num_threads", "?")), bool(r.get("trace")),
               bool(r.get("require_every_slot")), bool(r.get("inject_delay")),
               tuple(r["trials"][0]["pixels"]) if r.get("trials") else ())
        if r.get("physical"):
            key = (*key[:-1], (r["connector"], r["refresh_mhz"]))
        if r.get("scene"):
            key = (*key[:-1], (r["backend"], r["scene"]["setup"]))
        groups[key].append(r)
    page = [f"""<!doctype html><html lang="zh-CN"><meta charset="utf-8">
    <meta name="viewport" content="width=device-width,initial-scale=1">
    <meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'">
    <title>Tessera · 性能历史</title><style>{STYLE}</style><main>
    <header><small>TESSERA &nbsp; / &nbsp; PERFORMANCE</small><h1>性能历史</h1>
    <p>{len(records)} 次运行 · {len(groups)} 组配置 · 时间采用 UTC</p>
    点击数据点定位运行，展开行查看原始指标。提交号后的 + 表示本地改动。</header>"""]
    if analysis:
        page.append(f'<section><h2>基线检查</h2>共比较 {analysis["compared"]} 次，'
                    f'阈值 {analysis["max_regression_pct"]:g}%，检出 {len(analysis["findings"])} 个指标回退。'
                    f'<p>最近一次与基线相比，')
        for scope, name in zip(SCOPES, ("全屏", "遮挡")):
            m = analysis["latest_metrics"][scope]
            tone = "bad" if m["regression"] else "ok"
            page.append(f'{name}耗时 <b class="{tone}">{m["change_pct"]:+.2f}%</b> '
                        f'（p = {m["p_value"]:.3g}）')
        page.append("</p>")
        for finding in analysis["findings"]:
            page.append(f'<p class="bad">{finding["scope"]} · '
                        f'<a href="#r{finding["first_flagged"]}">首次告警</a> · '
                        f'耗时增加 {finding["metrics"]["change_pct"]:.2f}%</p>')
        page.append(f'<details><summary>比较范围与统计依据</summary>'
                    f'<pre>{escape(json.dumps(analysis, indent=2))}</pre></details></section>')
    for (kind, host, workers, trace, strict, control, pixels), rows in sorted(
            groups.items(), key=lambda item: item[1][-1]["started_at"], reverse=True):
        if kind == "numbered-drm-v1":
            title = "物理逐帧验证 · DRM"
            subtitle = f'{rows[0]["connector"]} · {rows[0]["refresh_mhz"]/1000:g} Hz · 图表仅含正常窗口'
            charts = chart("错过刷新 · 次", [(r, r["physical"]["missed_slots"])
                                       for r in rows if r.get("physical")], "#12689d")
        elif kind == "shm-six-v1" and rows[0].get("scene"):
            title = "物理 DRM" if rows[0]["backend"] == "drm" else "嵌套合成"
            mode = rows[0]["scene"]["mode"]
            subtitle = f'{mode["width"]} × {mode["height"]} · {mode["refresh_mhz"]/1000:g} Hz · SHM 60 Hz'
            charts = chart("预算超限 · 帧", [(r, r["scene"]["misses"]) for r in rows], "#12689d")
            repaint = [(r, r["scene"]["phases"]["covered"]["repaint_pct"]) for r in rows]
            charts += chart("遮挡重绘 · %", [(r, v) for r, v in repaint if v is not None], "#008778")
        elif kind == "covered-video-v1":
            title = "离屏合成"
            subtitle = (f"每帧重绘像素 {pixels[0]:,} / {pixels[1]:,} · 每点为一次运行的中位数"
                        if pixels else "未完成测量")
            charts = "".join(chart(name, [(r, median(t[k] for t in r["trials"]))
                                          for r in rows if r.get("trials")], color)
                             for k, name, color in zip(SCOPES, ("全屏 · ms / 帧", "遮挡 · ms / 帧"),
                                                       ("#12689d", "#008778")))
        elif kind == "shm-six-v1":
            title, subtitle, charts = "合成采集失败", "未完成六阶段采样", ""
        else:
            title = "窗口节奏 · 120 Hz" + (" · 延迟对照" if control else "")
            subtitle = f"渲染线程 {workers} · " + ("严格" if strict else "区间") + (" · 追踪" if trace else "")
            if kind == "legacy":
                subtitle += " · 旧报告缺少环境信息，仅供回看"
            charts = chart("重复时隙 · 次", [(r, len(r["pacing"]["repeats"])) for r in rows if r.get("pacing")],
                           "#12689d") + chart("采样最大迟到 · μs", [(r, r["pacing"]["observer_max_lateness_us"])
                                                           for r in rows if r.get("pacing")], "#008778")
        page.append(f'<article><h2>{title}</h2><small>{escape(host[:10])} · {escape(subtitle)}</small>'
                    f'<div class="grid">{charts}</div>{"".join(map(detail, reversed(rows)))}</article>')
    return "".join(page) + "</main></html>"
