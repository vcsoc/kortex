#!/usr/bin/env python3
"""Rewrite a float32 safetensors file with its 2-D float weights stored as float16.

1-D tensors (biases, LayerNorm) stay float32; non-float tensors are copied unchanged. The runtime
widens float16 back to float32 at load, so this only halves the size of the embedded model.
usage: convert_f16.py in.safetensors out.safetensors
"""
import json, struct, sys

src, dst = sys.argv[1], sys.argv[2]
raw = open(src, "rb").read()
(hlen,) = struct.unpack("<Q", raw[:8])
header = json.loads(raw[8:8 + hlen])
meta = header.pop("__metadata__", None)
base = 8 + hlen
out_header, chunks, offset = {}, [], 0
for name in sorted(header):
    info = header[name]
    a, b = info["data_offsets"]
    data = raw[base + a: base + b]
    dtype = info["dtype"]
    if dtype == "F32" and len(info["shape"]) == 2:
        n = len(data) // 4
        floats = struct.unpack(f"<{n}f", data)
        data = struct.pack(f"<{n}e", *floats)
        dtype = "F16"
    out_header[name] = {"dtype": dtype, "shape": info["shape"], "data_offsets": [offset, offset + len(data)]}
    chunks.append(data)
    offset += len(data)
if meta:
    out_header["__metadata__"] = meta
blob = json.dumps(out_header, separators=(",", ":")).encode()
blob += b" " * ((8 - len(blob) % 8) % 8)
with open(dst, "wb") as f:
    f.write(struct.pack("<Q", len(blob)))
    f.write(blob)
    for c in chunks:
        f.write(c)
print("wrote", dst, offset + 8 + len(blob), "bytes")
