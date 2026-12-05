#!/usr/bin/env python3
"""Make accent-crystal.glb: the default player with a crystal floating over its
head whose material is named `accent`, so it takes the pack's accent color.

    python3 assets/models/examples/accent-crystal.py
    LAUNCHER_TEST_MODEL=assets/models/examples/accent-crystal.glb target/fast/harmoniya-launcher
"""

import json
import os
import struct

HERE = os.path.dirname(os.path.abspath(__file__))
SRC = os.path.join(HERE, "..", "player.glb")
OUT = os.path.join(HERE, "accent-crystal.glb")

data = open(SRC, "rb").read()
jlen = struct.unpack_from("<I", data, 12)[0]
doc = json.loads(data[20 : 20 + jlen])
blob = bytearray(data[28 + jlen :])

# An octahedron (a long diamond), flat faces: three corners of its own per face.
w, h = 0.16, 0.26
top, bottom = (0, h, 0), (0, -h, 0)
ring = [(w, 0, 0), (0, 0, w), (-w, 0, 0), (0, 0, -w)]
positions = []
for i in range(4):
    a, b = ring[i], ring[(i + 1) % 4]
    positions += [top, b, a, bottom, a, b]
flat = [c for p in positions for c in p]


def add_view(raw):
    while len(blob) % 4:
        blob.append(0)
    doc["bufferViews"].append({"buffer": 0, "byteOffset": len(blob), "byteLength": len(raw)})
    blob.extend(raw)
    return len(doc["bufferViews"]) - 1


view = add_view(struct.pack(f"<{len(flat)}f", *flat))
doc["accessors"].append({
    "bufferView": view, "componentType": 5126, "count": len(positions), "type": "VEC3",
    "min": [min(p[i] for p in positions) for i in range(3)],
    "max": [max(p[i] for p in positions) for i in range(3)],
})
doc["materials"].append({"name": "accent", "pbrMetallicRoughness": {"baseColorFactor": [1, 1, 1, 1]}, "doubleSided": True})
doc["meshes"].append({"name": "crystal", "primitives": [{"attributes": {"POSITION": len(doc["accessors"]) - 1}, "material": len(doc["materials"]) - 1}]})
doc["nodes"].append({"name": "crystal", "mesh": len(doc["meshes"]) - 1, "translation": [0, 0.9, 0], "rotation": [0, 0.3826834, 0, 0.9238795]})
head = next(i for i, n in enumerate(doc["nodes"]) if n.get("name") == "head" and "mesh" not in n)
doc["nodes"][head].setdefault("children", []).append(len(doc["nodes"]) - 1)
doc["buffers"][0]["byteLength"] = len(blob)

js = json.dumps(doc, separators=(",", ":")).encode()
js += b" " * ((-len(js)) % 4)
while len(blob) % 4:
    blob.append(0)
with open(OUT, "wb") as f:
    f.write(struct.pack("<4sII", b"glTF", 2, 28 + len(js) + len(blob)))
    f.write(struct.pack("<I4s", len(js), b"JSON") + js)
    f.write(struct.pack("<I4s", len(blob), b"BIN\0") + bytes(blob))
print(OUT)
