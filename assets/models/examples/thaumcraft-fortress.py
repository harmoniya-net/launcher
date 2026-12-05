#!/usr/bin/env python3
"""Make thaumcraft-fortress.glb: the default player (player.glb, its rig and its idle/inactive
clips) wearing the full Thaumium Fortress set with goggles, plus Boots of the Traveller.

    python3 assets/models/examples/thaumcraft-fortress.py [path/to/thaumcraft]
    LAUNCHER_TEST_MODEL=assets/models/examples/thaumcraft-fortress.glb target/fast/harmoniya-launcher

The armor is read from the Thaumcraft 1.21.1 port's part models (models/part/armor/fortress/*.json),
the same pieces FortressArmorModels hangs on the biped with a full set worn. Each JSON is in the
local space of its limb in model pixels (y down, the face toward -z); a `neoforge:elements` child
carries a `transform.matrix` in block units. A limb-space pixel (x, y, z) lands at
(-x, -y, z) / 16 under the matching group node of player.glb (pivot at the limb's rotation point,
the player faces -Z), so the armor follows the clips' limb rotations as is.
"""

import json
import math
import os
import struct
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
SRC = os.path.join(HERE, "..", "player.glb")
OUT = os.path.join(HERE, "thaumcraft-fortress.glb")
TC = sys.argv[1] if len(sys.argv) > 1 else os.path.expanduser("~/thaumcraft")
ASSETS = os.path.join(TC, "src", "main", "resources", "assets", "thaumcraft")
PARTS = os.path.join(ASSETS, "models", "part", "armor")

HEAD_SCALE = 1.01  # PartArmorModel draws the head pieces 1% larger, over the helmet layer

# (group node in player.glb, part model) -- the fortress pieces a full set shows, with goggles.
FORTRESS = [
    ("head", "fortress/head"),
    ("head", "fortress/head_flap"),
    ("head", "fortress/head_ornament"),
    ("head", "fortress/head_goggles"),
    ("body", "fortress/chest_body"),
    ("body", "fortress/chest_body_book"),
    ("body", "fortress/chest_body_scroll"),
    ("right_arm", "fortress/chest_right_arm"),
    ("right_arm", "fortress/chest_right_arm_plate1"),
    ("right_arm", "fortress/chest_right_arm_plate2"),
    ("left_arm", "fortress/chest_left_arm"),
    ("left_arm", "fortress/chest_left_arm_plate1"),
    ("left_arm", "fortress/chest_left_arm_plate2"),
    ("body", "fortress/legs_body"),
    ("right_leg", "fortress/legs_right_leg"),
    ("right_leg", "fortress/legs_right_leg_plate1"),
    ("right_leg", "fortress/legs_right_leg_plate2"),
    ("left_leg", "fortress/legs_left_leg"),
    ("left_leg", "fortress/legs_left_leg_plate1"),
    ("left_leg", "fortress/legs_left_leg_plate2"),
]

# Vanilla FaceInfo corner order per face (0 = min, 1 = max of x, y, z), the UV corners going
# (u1,v1) (u1,v2) (u2,v2) (u2,v1).
FACES = {
    "down": [(0, 0, 1), (0, 0, 0), (1, 0, 0), (1, 0, 1)],
    "up": [(0, 1, 0), (0, 1, 1), (1, 1, 1), (1, 1, 0)],
    "north": [(1, 1, 0), (1, 0, 0), (0, 0, 0), (0, 1, 0)],
    "south": [(0, 1, 1), (0, 0, 1), (1, 0, 1), (1, 1, 1)],
    "west": [(0, 1, 0), (0, 0, 0), (0, 0, 1), (0, 1, 1)],
    "east": [(1, 1, 1), (1, 0, 1), (1, 0, 0), (1, 1, 0)],
}


def face_quads(element, matrix=None):
    """[(4 limb-space pixel corners, 4 uvs in 0..1)] of a JSON element."""
    lo, hi = element["from"], element["to"]
    out = []
    for name, corners in FACES.items():
        face = element["faces"].get(name)
        if not face:
            continue
        u1, v1, u2, v2 = face.get("uv", [0, 0, 16, 16])
        uvs = [(u1, v1), (u1, v2), (u2, v2), (u2, v1)]
        r = face.get("rotation", 0) // 90
        uvs = [uvs[(i + r) % 4] for i in range(4)]
        pts = []
        for c in corners:
            p = [hi[a] if c[a] else lo[a] for a in range(3)]
            if matrix:  # block units in, block units out
                q = [p[0] / 16, p[1] / 16, p[2] / 16, 1.0]
                p = [16 * sum(matrix[i][k] * q[k] for k in range(4)) for i in range(3)]
            pts.append(p)
        out.append((pts, [(u / 16, v / 16) for u, v in uvs]))
    return out


def part_quads(path):
    return part_quads_file(os.path.join(PARTS, path + ".json"))


def part_quads_file(file):
    j = json.load(open(file))
    if "children" not in j:
        j = {"children": {"main": j}}
    quads = []
    for child in j["children"].values():
        m = child.get("transform", {}).get("matrix")
        for e in child["elements"]:
            quads += face_quads(e, m)
    return quads


def box_quads(x, y, z, w, h, d, u, v, grow, tw, th, inner=None, bottom=None):
    """A ModelPart cube (limb pixels, texture box at u, v) inflated by `grow` (its +x side by `inner`
    when given, its bottom by `bottom`), as JSON-style quads."""
    e = {
        "from": [x - grow, y - grow, z - grow],
        "to": [x + w + (grow if inner is None else inner), y + h + (grow if bottom is None else bottom), z + d + grow],
        "faces": {},
    }
    s = lambda a, b: [a * 16 / tw, b * 16 / th]
    # Model-space faces: y grows down, so the JSON "up" face (max y) is the cube's bottom.
    e["faces"]["north"] = {"uv": s(u + d, v + d) + s(u + d + w, v + d + h)}
    e["faces"]["south"] = {"uv": s(u + 2 * d + 2 * w, v + d) + s(u + 2 * d + w, v + d + h)}
    e["faces"]["east"] = {"uv": s(u + d + w, v + d) + s(u + 2 * d + w, v + d + h)}
    e["faces"]["west"] = {"uv": s(u + d, v + d) + s(u, v + d + h)}
    e["faces"]["down"] = {"uv": s(u + d, v) + s(u + d + w, v + d)}  # top of the cube
    e["faces"]["up"] = {"uv": s(u + d + w, v) + s(u + d + 2 * w, v + d)}  # bottom
    return face_quads(e)


def to_stage(quads, scale=1.0):
    """Limb pixels -> glTF units under the limb's group node; triangles wound for the flipped axes."""
    pos, uv, idx = [], [], []
    for pts, uvs in quads:
        base = len(pos)
        for p, t in zip(pts, uvs):
            pos.append((-p[0] / 16 * scale, -p[1] / 16 * scale, p[2] / 16 * scale))
            uv.append(t)
        idx += [base, base + 1, base + 2, base, base + 2, base + 3]
    return pos, uv, idx


data = open(SRC, "rb").read()
jlen = struct.unpack_from("<I", data, 12)[0]
doc = json.loads(data[20 : 20 + jlen])
blob = bytearray(data[28 + jlen :])


def add_view(raw, target=None):
    while len(blob) % 4:
        blob.append(0)
    v = {"buffer": 0, "byteOffset": len(blob), "byteLength": len(raw)}
    if target:
        v["target"] = target
    doc["bufferViews"].append(v)
    blob.extend(raw)
    return len(doc["bufferViews"]) - 1


def add_accessor(values, kind, ctype=5126, target=None):
    flat = [c for v in values for c in (v if isinstance(v, tuple) else (v,))]
    fmt = "f" if ctype == 5126 else "I"
    a = {"bufferView": add_view(struct.pack(f"<{len(flat)}{fmt}", *flat), target), "componentType": ctype, "count": len(values), "type": kind}
    if kind == "VEC3":
        a["min"] = [min(v[i] for v in values) for i in range(3)]
        a["max"] = [max(v[i] for v in values) for i in range(3)]
    doc["accessors"].append(a)
    return len(doc["accessors"]) - 1


def add_material(name, png):
    doc.setdefault("images", []).append({"bufferView": add_view(open(png, "rb").read()), "mimeType": "image/png", "name": name})
    doc.setdefault("samplers", []).append({"magFilter": 9728, "minFilter": 9728, "wrapS": 33071, "wrapT": 33071})
    doc.setdefault("textures", []).append({"sampler": len(doc["samplers"]) - 1, "source": len(doc["images"]) - 1, "name": name})
    doc["materials"].append({
        "name": name,
        "pbrMetallicRoughness": {"metallicFactor": 0, "roughnessFactor": 1, "baseColorTexture": {"index": len(doc["textures"]) - 1}},
        "alphaMode": "MASK", "alphaCutoff": 0.05, "doubleSided": True,
    })
    return len(doc["materials"]) - 1


groups = {n.get("name"): i for i, n in enumerate(doc["nodes"]) if "mesh" not in n}
triangles = 0


def attach(group, name, quads, material, scale=1.0):
    global triangles
    pos, uv, idx = to_stage(quads, scale)
    prim = {
        "attributes": {"POSITION": add_accessor(pos, "VEC3", target=34962), "TEXCOORD_0": add_accessor(uv, "VEC2", target=34962)},
        "indices": add_accessor(idx, "SCALAR", ctype=5125, target=34963),
        "material": material,
    }
    doc["meshes"].append({"name": name, "primitives": [prim]})
    doc["nodes"].append({"name": name, "mesh": len(doc["meshes"]) - 1})
    doc["nodes"][groups[group]].setdefault("children", []).append(len(doc["nodes"]) - 1)
    triangles += len(idx) // 3


fortress = add_material("fortress", os.path.join(ASSETS, "textures", "models", "fortress_armor.png"))
by_group = {}
for group, path in FORTRESS:
    by_group.setdefault(group, []).extend(part_quads(path))
for group, quads in by_group.items():
    attach(group, "fortress_" + group, quads, fortress, HEAD_SCALE if group == "head" else 1.0)

# Boots of the Traveller: the vanilla boots layer (the leg cube from u0 v16). The stage draws without light,
# so vanilla's two overlapping boots read as one dark block: they keep the 1 px inflation but stop at the
# middle between the legs (whose pivots sit 1.9 px out) instead of overlapping, end at the feet with no
# sole (the stage looks down on them; vanilla's sole hangs 1 px below the feet and showed as a slab under
# each leg as the legs turn), and their sides take a
# darker copy of the material, the shade Minecraft gives an east/west face.
BOOTS_SIDE = 0.7
png = os.path.join(ASSETS, "textures", "models", "armor", "bootstraveler_layer_1.png")
boots = add_material("boots_traveller", png)
doc["materials"].append(dict(doc["materials"][boots], name="boots_traveller_side"))
doc["materials"][-1]["pbrMetallicRoughness"] = dict(doc["materials"][boots]["pbrMetallicRoughness"], baseColorFactor=[BOOTS_SIDE, BOOTS_SIDE, BOOTS_SIDE, 1])
boots_side = len(doc["materials"]) - 1
right = box_quads(-2, 0, -2, 4, 12, 4, 0, 16, 1.0, 64, 32, inner=-0.1, bottom=0.0)  # down, up, north, south, west, east
left = [([(-p[0], p[1], p[2]) for p in reversed(pts)], list(reversed(uvs))) for pts, uvs in right]  # mirrored, as vanilla's
for group, quads in (("right_leg", right), ("left_leg", left)):
    attach(group, "boots_" + group, [quads[0]] + quads[2:4], boots)  # no sole ("up": the bottom)
    attach(group, "boots_side_" + group, quads[4:], boots_side)

# A staff in the right hand: an obsidian core, void metal caps and a focus, built as the port's WandModel draws
# a staff (its boxes and pose steps) at the third-person item size (wand_casting_staff.json's 0.625). The
# focus cube wears the pack's accent color: its texture (models/wand.png) is gray and the mod tints it with
# the focus color. It hangs on its own `staff` node at the hand, held across the fist as a pole is (the
# clips turn it to stand upright with the arm held forward); the mod's own third-person pose points it
# forward from the hip, which barely shows on the stage.
STAFF_ROD = "obsidian"
STAFF_CAP = "void"
STAFF_GRIP = 0.685  # where the hand holds it, from the bottom end: high, as a wizard holds a staff, its foot a little off the ground
HAND = (1 / 16, -8.5 / 16, 0.0)  # the grip in the right arm group: arm center, inside the hand (the arm ends 10 px below the shoulder)


def mat_mul(a, b):
    return [[sum(a[i][k] * b[k][j] for k in range(4)) for j in range(4)] for i in range(4)]


def translate(x, y, z):
    return [[1, 0, 0, x], [0, 1, 0, y], [0, 0, 1, z], [0, 0, 0, 1]]


def scale(x, y, z):
    return [[x, 0, 0, 0], [0, y, 0, 0], [0, 0, z, 0], [0, 0, 0, 1]]


def rot_x(deg):
    c, s_ = math.cos(math.radians(deg)), math.sin(math.radians(deg))
    return [[1, 0, 0, 0], [0, c, -s_, 0], [0, s_, c, 0], [0, 0, 0, 1]]


def chain(*ms):
    out = translate(0, 0, 0)
    for m in ms:
        out = mat_mul(out, m)
    return out


def placed(quads, m):
    """Quads in pixels (as a ModelPart or block model lays them out) under pose `m` (blocks), in pixels."""
    out = []
    for pts, uvs in quads:
        q = []
        for p in pts:
            v = [p[0] / 16, p[1] / 16, p[2] / 16, 1.0]
            q.append([16 * sum(m[i][k] * v[k] for k in range(4)) for i in range(3)])
        out.append((q, uvs))
    return out


# WandModel.renderWand for a staff (y down, so the focus end, at its low y, is on top).
WAND = chain(scale(0.625, 0.625, 0.625), translate(0, 0.2, 0))
box = lambda u, v, x, y, z, w, h, d: box_quads(x, y, z, w, h, d, u, v, 0.0, 32, 32)
rod = placed(box(0, 8, -1, 1, -1, 2, 18, 2), chain(WAND, translate(0, -0.1, 0), scale(1.2, 2.0, 1.2)))
caps_at = chain(WAND, scale(1.3, 1.1, 1.3))
band_at = chain(caps_at, translate(0, 0.225, 0))
caps = (placed(box(0, 0, -1, -1, -1, 2, 2, 2), caps_at)
        + placed(box(0, 0, -1, -1, -1, 2, 2, 2), chain(band_at, scale(1.0, 0.66, 1.0)))
        + placed(box(0, 0, -1, 19, -1, 2, 2, 2), chain(band_at, translate(0, 0.65, 0))))
focus = placed(part_quads_file(os.path.join(ASSETS, "models", "part", "wand_focus.json")),
               chain(WAND, translate(0, -0.0475, 0), scale(0.525, 0.5525, 0.525)))
ys = [p[1] for pts, _ in rod + caps + focus for p in pts]  # y down: max is the bottom end
grip = max(ys) - STAFF_GRIP * (max(ys) - min(ys))
staff_parts = [placed(q, translate(0, -grip / 16, 0)) for q in (rod, caps, focus)]

doc["nodes"].append({"name": "staff", "translation": list(HAND)})
doc["nodes"][groups["right_arm"]]["children"].append(len(doc["nodes"]) - 1)
groups["staff"] = len(doc["nodes"]) - 1
TEX = os.path.join(ASSETS, "textures", "models")
attach("staff", "staff_rod", staff_parts[0], add_material("staff_rod", os.path.join(TEX, "wand_rod_%s.png" % STAFF_ROD)))
attach("staff", "staff_caps", staff_parts[1], add_material("staff_caps", os.path.join(TEX, "wand_cap_%s.png" % STAFF_CAP)))
attach("staff", "staff_focus", staff_parts[2], add_material("accent", os.path.join(TEX, "wand.png")))
print("staff: %.2f units, focus end up" % ((max(ys) - min(ys)) / 16))

# A livelier `idle` than the default player's (8 s loop): a wider stance, and once a loop the
# thaumaturge lifts the staff off the ground as if casting, the hand circling a little, looking up at it, the left arm
# swinging back for balance, then lowers it again. `inactive` is the default player's still pose holding
# the staff.
sys.path.insert(0, os.path.join(HERE, ".."))
import player as rig  # noqa: E402  (player.py: quat, wave, track, channels, thin)

LOOP = 8.0
HOLD = 75.0  # degrees the staff arm is held forward at rest, the staff upright in the fist, its foot on the ground
RAISE = 115.0  # degrees the staff arm is raised to cast, lifting the staff off the ground
WRIST = 15.0  # degrees the wrist tips the staff's top forward while it's lifted
STANCE = 4.0  # degrees each leg is turned out


def idle(t):
    breath = 0.5 - 0.5 * math.cos(2 * math.pi * t / 4.0)
    shift = rig.wave(t, LOOP)  # weight: +1 on the right leg
    cast = rig.track(t, [(0.0, 0.0), (1.6, 0.0), (2.6, 1.0), (5.0, 1.0), (6.3, 0.0), (LOOP, 0.0)])
    rest = 1.0 - cast
    swirl = (cast * rig.wave(t, 1.25), cast * rig.wave(t, 1.25, 0.25))  # the raised hand circles a little
    free_r, free_l = max(0.0, -shift), max(0.0, shift)
    arm_roll = 5.0 + 3.0 * breath - 1.6 * shift
    return {
        "player": [0.0, 5.0 * rig.wave(t, LOOP, 0.2) * rest - 8.0 * cast, 1.6 * shift - 1.5 * cast],
        "head": [-2.5 * breath + 18.0 * cast + 2.0 * rig.wave(t, LOOP, 0.25) * rest,
                 12.0 * rig.wave(t, LOOP, 0.1) * rest - 12.0 * cast, -1.3 * shift + 4.0 * cast],
        # Raised forward and up (pitch, the way Minecraft lifts an arm), turned out by the yaw, so the
        # arm's outer side keeps facing out; on the way it swings out to the side (an arc, not
        # straight at the camera).
        "right_arm": [HOLD + 1.5 * rig.wave(t, 4.0) * rest + (RAISE - HOLD) * cast + 4.0 * swirl[0], -10.0 * cast,
                      arm_roll * rest + 8.0 * cast + 12.0 * math.sin(math.pi * cast) + 4.0 * swirl[1]],
        # The staff is fixed in the fist (upright at rest), the wrist tipping its top forward a little
        # as the arm lifts it.
        "staff": [-HOLD - WRIST * cast, 0.0, 0.0],
        "left_arm": [-4.0 * rig.wave(t, 4.0, 0.5) * rest - 18.0 * cast, -6.0 * rig.wave(t, LOOP),
                     -7.0 - 3.0 * breath - 1.6 * shift - 14.0 * cast],
        "right_leg": [7.0 * free_r - 5.0 * cast, -6.0 * free_r, STANCE - 1.6 * shift - 2.0 * free_r + 2.0 * cast],
        "left_leg": [7.0 * free_l + 7.0 * cast, 6.0 * free_l, -STANCE - 1.6 * shift + 2.0 * free_l],
        "drop": 0.018 * breath + 0.012 * cast,
    }


def add_clip(name, length, fn):
    count = int(round(length * rig.FPS)) + 1
    times = [k / rig.FPS for k in range(count)]
    frames = [rig.channels(fn, t) for t in times]
    samplers, chans = [], []
    for node, (path, _) in frames[0].items():
        values = [f[node][1] for f in frames]
        if path == "rotation":  # neighbouring quaternions in the same hemisphere
            for k in range(1, len(values)):
                if sum(x * y for x, y in zip(values[k - 1], values[k])) < 0:
                    values[k] = tuple(-x for x in values[k])
        ts, vs = rig.thin(times, values, rig.TOLERANCE[path])
        inp = add_accessor(ts, "SCALAR")
        doc["accessors"][inp].update(min=[ts[0]], max=[ts[-1]])
        samplers.append({"input": inp, "output": add_accessor([tuple(v) for v in vs], "VEC%d" % len(vs[0])), "interpolation": "LINEAR"})
        chans.append({"sampler": len(samplers) - 1, "target": {"node": groups[node], "path": path}})
    doc["animations"] = [a for a in doc["animations"] if a["name"] != name] + [{"name": name, "samplers": samplers, "channels": chans}]


def inactive(t):
    """The default player's still pose, the staff arm held forward and the staff upright."""
    pose = rig.inactive(t)
    pose["right_arm"] = [HOLD, 4.0, 2.0]
    pose["staff"] = [-HOLD, 0.0, 0.0]
    return pose


add_clip("idle", LOOP, idle)
add_clip("inactive", 0.0, inactive)

doc["buffers"][0]["byteLength"] = len(blob)
js = json.dumps(doc, separators=(",", ":")).encode()
js += b" " * ((-len(js)) % 4)
while len(blob) % 4:
    blob.append(0)
with open(OUT, "wb") as f:
    f.write(struct.pack("<4sII", b"glTF", 2, 28 + len(js) + len(blob)))
    f.write(struct.pack("<I4s", len(js), b"JSON") + js)
    f.write(struct.pack("<I4s", len(blob), b"BIN\0") + bytes(blob))
print(f"{OUT}: {28 + len(js) + len(blob)} bytes, {triangles} armor triangles")
