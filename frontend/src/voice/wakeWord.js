import * as ort from "onnxruntime-web/wasm";
// Not in the package's exports: by path, so Vite serves them with the build.
import ortMjs from "../../node_modules/onnxruntime-web/dist/ort-wasm-simd-threaded.mjs?url";
import ortWasm from "../../node_modules/onnxruntime-web/dist/ort-wasm-simd-threaded.wasm?url";

// "OK Piuma", heard in the browser: openWakeWord's three small models, run with
// ONNX Runtime (WASM, one thread) on 80 ms of 16 kHz audio at a time. The same
// steps as the phone's (piuma-vault-mobile, native-voice WakeWord.kt):
//
//   audio (1280 samples, + 480 before it) → melspectrogram.onnx → 8 mel frames
//   the last 76 mel frames → embedding_model.onnx → one 96-value embedding
//   the last 21 embeddings (~1.7 s) → ok_piuma.onnx → a score from 0 to 1
//
// The models are in public/wakeword (the trained one from data/ml/wakeword).

const BASE = import.meta.env.BASE_URL;
const CHUNK = 1280; // 80 ms
const RAW = CHUNK + 480;
const MEL_WINDOW = 76;
const MEL_BINS = 32;
const EMB = 96;
const FEATS = 21;
const WARMUP = 5; // openWakeWord ignores the first predictions too

// Score at or above which it counts as "OK Piuma" (data/ml/wakeword/eval/v2.txt).
export const WAKE_THRESHOLD = 0.3;

ort.env.wasm.numThreads = 1; // no SharedArrayBuffer needed
ort.env.wasm.wasmPaths = { mjs: ortMjs, wasm: ortWasm };

let sessions = null;
const load = () => {
	if (!sessions) {
		const open = (name) =>
			ort.InferenceSession.create(`${BASE}wakeword/${name}`, {
				executionProviders: ["wasm"],
			});
		sessions = Promise.all([
			open("melspectrogram.onnx"),
			open("embedding_model.onnx"),
			open("ok_piuma.onnx"),
		]).catch((err) => {
			sessions = null;
			throw err;
		});
	}
	return sessions;
};

export default class WakeWord {
	constructor(onWake) {
		this.onWake = onWake;
		this.models = null;
		this.queue = [];
		this.busy = false;
		this.reset();
	}

	// Loads the models (once per page); throws when they can't be.
	async ready() {
		this.models = await load();
	}

	reset() {
		this.raw = new Float32Array(RAW);
		this.mel = new Float32Array(MEL_WINDOW * MEL_BINS).fill(1);
		this.feats = [];
		this.pending = new Int16Array(CHUNK);
		this.pendingN = 0;
		this.chunks = 0;
		this.queue = [];
	}

	// 16 kHz PCM16 samples, any number; the models run in order, off the caller.
	feed(samples) {
		let i = 0;
		while (i < samples.length) {
			const take = Math.min(CHUNK - this.pendingN, samples.length - i);
			this.pending.set(samples.subarray(i, i + take), this.pendingN);
			this.pendingN += take;
			i += take;
			if (this.pendingN === CHUNK) {
				this.queue.push(this.pending);
				this.pending = new Int16Array(CHUNK);
				this.pendingN = 0;
			}
		}
		// Behind by more than a second (a slow machine): drop the oldest.
		if (this.queue.length > 12) this.queue.splice(0, this.queue.length - 12);
		this.drain();
	}

	async drain() {
		if (this.busy || !this.models) return;
		this.busy = true;
		try {
			while (this.queue.length) {
				const score = await this.chunk(this.queue.shift());
				if (score >= WAKE_THRESHOLD) {
					this.reset();
					this.onWake(score);
					break;
				}
			}
		} finally {
			this.busy = false;
		}
	}

	async chunk(samples) {
		const [mel, emb, model] = this.models;
		this.raw.copyWithin(0, CHUNK);
		for (let k = 0; k < CHUNK; k++) this.raw[RAW - CHUNK + k] = samples[k];

		// Mel frames of this chunk (with 480 samples of context): x/10 + 2.
		const m = await mel.run({
			[mel.inputNames[0]]: new ort.Tensor("float32", this.raw, [1, RAW]),
		});
		const frames = m[mel.outputNames[0]].data; // [1, 1, frames, 32]
		const shift = frames.length / MEL_BINS;
		this.mel.copyWithin(0, shift * MEL_BINS);
		for (let k = 0; k < shift * MEL_BINS; k++)
			this.mel[(MEL_WINDOW - shift) * MEL_BINS + k] = frames[k] / 10 + 2;

		const e = await emb.run({
			[emb.inputNames[0]]: new ort.Tensor("float32", this.mel.slice(), [
				1,
				MEL_WINDOW,
				MEL_BINS,
				1,
			]),
		});
		this.feats.push(Float32Array.from(e[emb.outputNames[0]].data));
		if (this.feats.length > FEATS) this.feats.shift();
		this.chunks++;
		if (this.feats.length < FEATS || this.chunks < WARMUP) return 0;

		const flat = new Float32Array(FEATS * EMB);
		for (let k = 0; k < FEATS; k++) flat.set(this.feats[k], k * EMB);
		const out = await model.run({
			[model.inputNames[0]]: new ort.Tensor("float32", flat, [1, FEATS, EMB]),
		});
		return out[model.outputNames[0]].data[0];
	}
}
