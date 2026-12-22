"""Generate a read-only recipe to cache the encoder projections in Canary.

Developer-only utility. Requires onnx 1.20.1. No Python or extra model
is installed by the desktop client. Input is the original int8 decoder at
https://huggingface.co/istupakov/canary-1b-v2-onnx/tree/7a5091cce4a32c051058999c6316c2376f81bd08
(NVIDIA Canary 1B v2, ONNX export by istupakov, CC BY 4.0).
https://huggingface.co/nvidia/canary-1b-v2
https://creativecommons.org/licenses/by/4.0/

Usage: python scripts/canary_plan.py path/to/decoder-model.int8.onnx \
       src-tauri/src/stt/canary/plan.json
The two derived graphs exist only during generation and in local memory.
"""
import hashlib
import json
from pathlib import Path
import sys
import onnx
from onnx import helper

PIN = "52d83aa7aad41fbbe4f9dfcd341d784735a6eb4c6eb0d3290fc27a0d8ac39abf"


def digest(data):
    return hashlib.sha256(data).hexdigest()


def main(decoder, output):
    original = decoder.read_bytes()
    if digest(original) != PIN:
        raise ValueError("This generator requires the exact pinned Canary decoder")
    model = onnx.load_model_from_string(original)
    graph = model.graph
    # Follow the topologically sorted operators. This side depends solely on
    # the current recording. No token, prompt or previous decoder state may
    # feed it. Keep constants with their users.
    audio = ["encoder_embeddings", "encoder_mask"]
    token = ["input_ids", "decoder_mems"]
    assert {v.name for v in graph.input} == set(audio + token)
    params = {v.name for v in graph.initializer}
    fixed = params | set(audio) | {""}
    constant = params | {""}
    for node in graph.node:
        if all(x in constant for x in node.input):
            constant.update(node.output)
        if all(x in fixed for x in node.input):
            fixed.update(node.output)
    shared = sorted({x for node in graph.node if not set(node.input) <= fixed
                     for x in node.input if x in fixed - constant})
    assert len(shared) == 24
    metadata = {v.name: v for group in (graph.input, graph.output, graph.value_info)
                for v in group}

    def plan(name, inputs, outputs):
        # Trace back to the requested boundary and retain the original order.
        required = set(outputs)
        nodes = []
        for node in reversed(graph.node):
            if (set(node.output) - set(inputs)) & required:
                nodes.append(node)
                required.update(node.input)
        produced = {x for node in nodes for x in node.output}
        assert required - produced - params - {""} == set(inputs)
        sub = helper.make_graph(list(reversed(nodes)), name,
                                [metadata[k] for k in inputs],
                                [metadata[k] for k in outputs],
                                [v for v in graph.initializer if v.name in required])
        cut = helper.make_model(sub, opset_imports=model.opset_import,
                                ir_version=model.ir_version)
        onnx.checker.check_model(cut)
        encoded = cut.SerializeToString()
        pieces = []

        def copy(start, end):
            if pieces and pieces[-1].get("copy", [None, None])[1] == start:
                pieces[-1]["copy"][1] = end
            else:
                pieces.append({"copy": [start, end]})

        # All nodes, inputs, outputs and weights already exist in the file.
        # Reuse adjacent serialized protobuf fields. Only model headers and
        # the tags for new inputs/outputs differ. No tensors in the recipe.
        pos = 0
        for group in (sub.node, sub.initializer, sub.input, sub.output):
            cursor = 0
            for value in group:
                wire = value.SerializeToString()
                at = encoded.index(wire, pos)
                try:
                    src = original.index(wire, cursor)
                except ValueError:
                    src = original.index(wire)
                if src >= at-pos and original[src-(at-pos):src] == encoded[pos:at]:
                    copy(src-(at-pos), src+len(wire))
                else:
                    if at != pos:
                        pieces.append({"header": list(encoded[pos:at])})
                    copy(src, src+len(wire))
                pos = at+len(wire)
                cursor = src+len(wire)
        if pos < len(encoded):
            pieces.append({"header": list(encoded[pos:])})
        assert sum(len(p.get("header", [])) for p in pieces) < 256
        actual = hashlib.sha256()
        for p in pieces:
            if "copy" in p:
                actual.update(memoryview(original)[slice(*p["copy"])])
            else:
                actual.update(bytes(p["header"]))
        assert actual.hexdigest() == digest(encoded)
        return dict(length=len(encoded), sha256=digest(encoded), pieces=pieces)

    cross = plan("cross", audio, shared)
    step = plan("step", token + shared, [v.name for v in graph.output])
    # Each source range gets its own line for readable diffs.
    result = dict(source=PIN, size=len(original), cross=cross, step=step)
    chunks = []
    for key in ("cross", "step"):
        parts = result[key].pop("pieces")
        result[key]["pieces"] = "PIECES"
        chunks.append(",\n".join("      " + json.dumps(p) for p in parts))
    text = json.dumps(result, indent=2)
    for chunk in chunks:
        text = text.replace('"PIECES"', "[\n" + chunk + "\n    ]", 1)
    output.write_text(text + "\n", encoding="utf-8")


if __name__ == "__main__":
    main(*(Path(x) for x in sys.argv[1:]))
