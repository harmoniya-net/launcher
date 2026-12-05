#!/usr/bin/env python3
"""Rebuild the default stage model's idle animation (assets/models/player.glb).

    python3 assets/models/player.py

Reads player.glb, drops any `sword` subtree and every animation, writes the
clips in CLIPS (sampled from the curves below; the launcher plays them in random
order) and packs the buffer again so nothing unused stays in the file. Safe to
run again after tweaking the curves.

Rig (Blockbench export, Y up, the player faces +Z, 1 unit = 16 px):
  player (root, at the feet)
    body (pivot at the neck, y 1.5): body/jacket meshes, head, right_arm, left_arm
      head (pivot at the neck)
      right_arm / left_arm (pivot at the shoulder)
    right_leg / left_leg (pivot at the hip, y 0.75)
"""

import json
import math
import os
import struct

HERE = os.path.dirname(os.path.abspath(__file__))
PATH = os.path.join(HERE, "player.glb")

FPS = 30  # sampling rate; keys are then thinned to what linear interpolation needs
DEG = math.pi / 180
# Largest error a dropped key may cause: quaternion components / units.
TOLERANCE = {"rotation": 0.0012, "translation": 0.0004}


def wave(t, period, phase=0.0):
    return math.sin(2 * math.pi * (t / period + phase))


def ease(x):
    x = min(max(x, 0.0), 1.0)
    return x * x * (3 - 2 * x)


def track(t, keys):
    """Piecewise smoothstep through (time, value) keys; 0 before and after them."""
    if t <= keys[0][0] or t >= keys[-1][0]:
        return keys[0][1] if t <= keys[0][0] else keys[-1][1]
    for (t0, v0), (t1, v1) in zip(keys, keys[1:]):
        if t0 <= t <= t1:
            return v0 + (v1 - v0) * ease((t - t0) / (t1 - t0))
    return 0.0


def quat(pitch, yaw, roll):
    """Degrees about X, Y, Z, applied roll, then pitch, then yaw (q = Y * X * Z)."""

    def axis(a, v):
        s = math.sin(v * DEG / 2)
        return (a[0] * s, a[1] * s, a[2] * s, math.cos(v * DEG / 2))

    def mul(a, b):
        ax, ay, az, aw = a
        bx, by, bz, bw = b
        return (
            aw * bx + ax * bw + ay * bz - az * by,
            aw * by - ax * bz + ay * bw + az * bx,
            aw * bz + ax * by - ay * bx + az * bw,
            aw * bw - ax * bx - ay * by - az * bz,
        )

    return mul(mul(axis((0, 1, 0), yaw), axis((1, 0, 0), pitch)), axis((0, 0, 1), roll))


# Directions (the player faces -Z): +pitch on an arm or leg swings it forward,
# +pitch on the head looks up; +yaw turns to the player's left; +roll on the
# right arm lifts it out to the side (-roll on the left arm).
#
# `idle` (the selected pack) loops every 6 s: breathing, a weight shift from leg
# to leg with the free leg bending a little, loose arms. The legs stand a little
# apart (`SPREAD`). `inactive` (the packs beside it) is one still pose, so the
# launcher draws it once.

SWAY = 1.2  # degrees the body leans over the standing leg
SPREAD = 2.0  # degrees each leg is turned out to the side


def idle(t):
    """Per-joint (pitch, yaw, roll) in degrees, plus the body's drop in units."""
    breath = 0.5 - 0.5 * math.cos(2 * math.pi * t / 3.0)  # 0 -> 1 -> 0 every 3 s
    shift = wave(t, 6.0)  # weight: +1 on the right leg, -1 on the left
    free_r = max(0.0, -shift)  # the leg carrying less weight bends a little
    free_l = max(0.0, shift)
    return {
        "player": [0.0, 1.2 * shift, SWAY * shift],  # hips turn a little with the lean
        "head": [-2.0 * breath + 1.5 * wave(t, 6.0, 0.25), 6.0 * wave(t, 6.0, 0.1), -0.8 * SWAY * shift],
        "right_arm": [2.0 * wave(t, 6.0) + 1.0 * wave(t, 3.0), 5.0 * wave(t, 6.0), 3.0 + 2.0 * breath - SWAY * shift],
        "left_arm": [-2.0 * wave(t, 6.0) + 1.0 * wave(t, 3.0, 0.5), -5.0 * wave(t, 6.0), -3.0 - 2.0 * breath - SWAY * shift],
        "right_leg": [5.0 * free_r, -5.0 * free_r, SPREAD - SWAY * shift - 1.5 * free_r],
        "left_leg": [5.0 * free_l, 5.0 * free_l, -SPREAD - SWAY * shift + 1.5 * free_l],
        "drop": 0.012 * breath,
    }


def inactive(t):
    """Waiting: looking ahead, weight on the left leg, arms hanging."""
    return {
        "player": [0.0, 0.0, -1.5],
        "head": [0.0, 0.0, 1.2],
        "right_arm": [-2.0, 4.0, 2.0],
        "left_arm": [3.0, -4.0, -1.0],
        "right_leg": [6.0, -6.0, 0.0],
        "left_leg": [0.0, 0.0, 1.5],
        "drop": 0.0,
    }


CLIPS = {
    "idle": (6.0, idle),
    "inactive": (0.0, inactive),
}


def channels(fn, t):
    """node -> (path, value) at `t`."""
    p = fn(t)
    out = {name: ("rotation", quat(*p[name])) for name in p if name != "drop"}
    out["body"] = ("translation", (0.0, 1.5 - p["drop"], 0.0))
    return out


def thin(times, values, tol):
    """Drop the keys linear interpolation can recreate within `tol`."""
    keep = [0]
    i = 0
    while i < len(times) - 1:
        j = i + 2
        while j < len(times):
            t0, t1 = times[i], times[j]
            ok = all(
                abs(values[i][c] + (values[j][c] - values[i][c]) * (times[k] - t0) / (t1 - t0) - values[k][c]) <= tol
                for k in range(i + 1, j)
                for c in range(len(values[0]))
            )
            if not ok:
                break
            j += 1
        i = j - 1
        keep.append(i)
    return [times[k] for k in keep], [values[k] for k in keep]


def main():
    data = open(PATH, "rb").read()
    jlen = struct.unpack_from("<I", data, 12)[0]
    doc = json.loads(data[20 : 20 + jlen])
    blob = data[28 + jlen :]

    def view_bytes(v):
        bv = doc["bufferViews"][v]
        o = bv.get("byteOffset", 0)
        return blob[o : o + bv["byteLength"]]

    # Drop the sword subtree (and the meshes, material and texture only it uses).
    nodes = doc["nodes"]
    dead = set()
    stack = [i for i, n in enumerate(nodes) if n.get("name") == "sword"]
    while stack:
        i = stack.pop()
        dead.add(i)
        stack += nodes[i].get("children", [])
    keep_nodes = [i for i in range(len(nodes)) if i not in dead]
    node_map = {old: new for new, old in enumerate(keep_nodes)}
    used_meshes = sorted({nodes[i]["mesh"] for i in keep_nodes if "mesh" in nodes[i]})
    mesh_map = {old: new for new, old in enumerate(used_meshes)}
    used_mats = sorted({p["material"] for m in used_meshes for p in doc["meshes"][m]["primitives"] if "material" in p})
    mat_map = {old: new for new, old in enumerate(used_mats)}
    used_tex = sorted({doc["materials"][m]["pbrMetallicRoughness"]["baseColorTexture"]["index"] for m in used_mats})
    tex_map = {old: new for new, old in enumerate(used_tex)}
    used_img = sorted({doc["textures"][t]["source"] for t in used_tex})
    img_map = {old: new for new, old in enumerate(used_img)}
    used_smp = sorted({doc["textures"][t]["sampler"] for t in used_tex})
    smp_map = {old: new for new, old in enumerate(used_smp)}

    out_views, out_accs, chunks = [], [], []
    offset = 0

    def add_view(raw, target=None):
        nonlocal offset
        pad = (-offset) % 4
        chunks.append(b"\0" * pad)
        offset += pad
        v = {"buffer": 0, "byteOffset": offset, "byteLength": len(raw)}
        if target:
            v["target"] = target
        chunks.append(raw)
        offset += len(raw)
        out_views.append(v)
        return len(out_views) - 1

    acc_map = {}

    def copy_acc(i):
        if i not in acc_map:
            a = dict(doc["accessors"][i])
            bv = doc["bufferViews"][a["bufferView"]]
            a["bufferView"] = add_view(view_bytes(a["bufferView"]), bv.get("target"))
            out_accs.append(a)
            acc_map[i] = len(out_accs) - 1
        return acc_map[i]

    meshes = []
    for m in used_meshes:
        mesh = json.loads(json.dumps(doc["meshes"][m]))
        for p in mesh["primitives"]:
            p["attributes"] = {k: copy_acc(v) for k, v in p["attributes"].items()}
            if "indices" in p:
                p["indices"] = copy_acc(p["indices"])
            if "material" in p:
                p["material"] = mat_map[p["material"]]
        meshes.append(mesh)

    images = []
    for i in used_img:
        img = dict(doc["images"][i])
        img["bufferView"] = add_view(view_bytes(img["bufferView"]))
        images.append(img)

    new_nodes = []
    for i in keep_nodes:
        n = dict(nodes[i])
        if "children" in n:
            n["children"] = [node_map[c] for c in n["children"] if c in node_map]
        if "mesh" in n:
            n["mesh"] = mesh_map[n["mesh"]]
        new_nodes.append(n)
    by_name = {}
    for i, n in enumerate(new_nodes):
        if "mesh" not in n:  # groups; mesh nodes reuse the group's name
            by_name[n.get("name")] = i

    animations = []
    for clip, (length, fn) in CLIPS.items():
        count = int(round(length * FPS)) + 1
        times = [k / FPS for k in range(count)]
        frames = [channels(fn, t) for t in times]
        samplers, chans = [], []
        for name, (path, _) in frames[0].items():
            values = [f[name][1] for f in frames]
            if path == "rotation":  # neighbouring quaternions in the same hemisphere
                for k in range(1, len(values)):
                    if sum(x * y for x, y in zip(values[k - 1], values[k])) < 0:
                        values[k] = tuple(-x for x in values[k])
            ts, vs = thin(times, values, TOLERANCE[path])
            out_accs.append({"bufferView": add_view(struct.pack(f"<{len(ts)}f", *ts)), "componentType": 5126, "count": len(ts), "type": "SCALAR", "min": [ts[0]], "max": [ts[-1]]})
            flat = [x for v in vs for x in v]
            out_accs.append({"bufferView": add_view(struct.pack(f"<{len(flat)}f", *flat)), "componentType": 5126, "count": len(ts), "type": f"VEC{len(vs[0])}"})
            samplers.append({"input": len(out_accs) - 2, "output": len(out_accs) - 1, "interpolation": "LINEAR"})
            chans.append({"sampler": len(samplers) - 1, "target": {"node": by_name[name], "path": path}})
        animations.append({"name": clip, "samplers": samplers, "channels": chans})


    out = {
        "asset": doc["asset"],
        "scenes": [{**s, "nodes": [node_map[n] for n in s["nodes"]]} for s in doc["scenes"]],
        "scene": doc.get("scene", 0),
        "nodes": new_nodes,
        "meshes": meshes,
        "materials": [
            {**doc["materials"][m], "pbrMetallicRoughness": {**doc["materials"][m]["pbrMetallicRoughness"], "baseColorTexture": {"index": tex_map[doc["materials"][m]["pbrMetallicRoughness"]["baseColorTexture"]["index"]]}}}
            for m in used_mats
        ],
        "textures": [{**doc["textures"][t], "source": img_map[doc["textures"][t]["source"]], "sampler": smp_map[doc["textures"][t]["sampler"]]} for t in used_tex],
        "samplers": [doc["samplers"][s] for s in used_smp],
        "images": images,
        "accessors": out_accs,
        "bufferViews": out_views,
        "buffers": [{"byteLength": offset}],
        "animations": animations,
    }
    js = json.dumps(out, separators=(",", ":")).encode()
    js += b" " * ((-len(js)) % 4)
    bin_ = b"".join(chunks)
    bin_ += b"\0" * ((-len(bin_)) % 4)
    total = 12 + 8 + len(js) + 8 + len(bin_)
    with open(PATH, "wb") as f:
        f.write(struct.pack("<4sII", b"glTF", 2, total))
        f.write(struct.pack("<I4s", len(js), b"JSON") + js)
        f.write(struct.pack("<I4s", len(bin_), b"BIN\0") + bin_)
    keys = sum(out_accs[s["input"]]["count"] for a in animations for s in a["samplers"])
    print(f"{PATH}: {total} bytes, {len(new_nodes)} nodes, {len(animations)} clips, {keys} keys")


if __name__ == "__main__":
    main()
