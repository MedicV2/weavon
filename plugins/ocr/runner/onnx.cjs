#!/usr/bin/env node
"use strict";

const fs = require("node:fs");
const ort = require("./onnxruntime_binding.node");

const maxValues = 1 << 26;
const device = process.env.WEAVON_OCR_DEVICE || "cpu";

// The native ONNX Runtime Node binding calls this constructor for CPU outputs.
class Tensor {
    constructor(type, data, dims) {
        this.type = type;
        this.data = data;
        this.dims = dims;
        this.location = "cpu";
    }
}

function readInput() {
    const input = fs.readFileSync(0);
    if (input.length < 22 || input.toString("latin1", 0, 6) !== "WOTR\x01\x04") {
        throw new Error("Expected a rank four tensor frame.");
    }
    const dims = Array.from({length: 4}, (_, i) => input.readUInt32LE(6 + i * 4));
    const count = dims.reduce((a, b) => a * b);
    if (!count || count > maxValues || input.length !== 22 + 4 * count) {
        throw new Error("The input dimensions do not match the frame.");
    }
    const data = new Float32Array(count);
    new Uint8Array(data.buffer).set(input.subarray(22));
    return new Tensor("float32", data, dims);
}

function writeHeader(dims) {
    if (![3, 4].includes(dims.length) || dims.reduce((a, b) => a * b) > maxValues) {
        throw new Error("Expected a rank three or four float tensor.");
    }
    const header = Buffer.alloc(6 + 4 * dims.length);
    header.write("WOTR\x01");
    header[5] = dims.length;
    dims.forEach((size, i) => header.writeUInt32LE(size, 6 + i * 4));
    fs.writeFileSync(1, header);
}

async function run() {
    const name = device === "metal" ? "webgpu" : device;
    if (!["cpu", "webgpu", "coreml"].includes(name) ||
        !ort.listSupportedBackends().some(ep => ep.name === name && ep.bundled)) {
        throw new Error(`ONNX Runtime does not provide ${name}.`);
    }
    ort.initOrtOnce(3, Tensor, false);
    const session = new ort.InferenceSession();
    const profile = process.env.WEAVON_OCR_PROFILE;
    const input = readInput();
    await session.loadModel(process.argv[2], {
        executionProviders: [{name}],
        intraOpNumThreads: name === "cpu" ? 8 : 1,
        ...(profile && {enableProfiling: true, profileFilePrefix: profile}),
    });
    if (session.inputMetadata.length !== 1 || session.outputMetadata.length !== 1) {
        throw new Error("The model must have one input and one output.");
    }
    const source = session.inputMetadata[0];
    const output = session.outputMetadata[0].name;
    const [count, ...shape] = input.dims;
    const stride = input.data.length / count;
    const batch = device === "metal" && source.shape[0] === -1 ? 16 : count;
    let rowShape;
    for (let i = 0; i < count; i += batch) {
        const n = Math.min(batch, count - i);
        const slice = input.data.subarray(i * stride, (i + n) * stride);
        const lines = new Tensor("float32", slice, [n, ...shape]);
        const result = await session.run({[source.name]: lines}, {[output]: null}, {});
        const {data, dims} = result[output];
        if (!(data instanceof Float32Array) || dims[0] !== n) {
            throw new Error("Unexpected model output.");
        }
        if (i === 0) {
            rowShape = dims.slice(1);
            writeHeader([count, ...rowShape]);
        } else if (dims.length !== rowShape.length + 1 || rowShape.some((d, j) => d !== dims[j + 1])) {
            throw new Error("The output shape changed between batches.");
        }
        fs.writeFileSync(1, data);
    }
    if (profile) session.endProfiling();
}

run().catch(error => {
    console.error(error.message);
    process.exitCode = 1;
});
