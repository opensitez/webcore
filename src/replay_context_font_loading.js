(function (native) {
    const responseRecords = new WeakMap();
    const fontRecords = new WeakMap();
    const fontSetRecords = new WeakMap();

    function record(receiver, records) {
        const state = records.get(receiver);
        if (state === undefined) throw new TypeError("Illegal invocation");
        return state;
    }

    class Response {
        get status() { return record(this, responseRecords).status; }
        get ok() { const status = this.status; return status >= 200 && status <= 299; }
        get url() { return record(this, responseRecords).url; }
        get bodyUsed() { return record(this, responseRecords).used; }
        async arrayBuffer() {
            const state = record(this, responseRecords);
            if (state.used) throw new TypeError("The response body was consumed");
            state.used = true;
            const bytes = state.bytes;
            state.bytes = null;
            return bytes;
        }
    }

    async function fetch(input, init) {
        const method = String(init?.method ?? "GET").toUpperCase();
        if (arguments.length === 0 || method !== "GET" || init?.body != null) {
            throw new TypeError("Expected a GET resource request");
        }
        const resource = native("fontFetchResource", String(input));
        if (resource === null) throw new TypeError("Unable to fetch the resource");
        const [status, url, bytes] = resource;
        const response = Object.create(Response.prototype);
        responseRecords.set(response, { status, url, bytes, used: false });
        return response;
    }

    class FontFace {
        constructor(family, source, descriptors = {}) {
            if (arguments.length < 2) throw new TypeError("Expected a font family and source");
            if (ArrayBuffer.isView(source)) source = source.buffer.slice(source.byteOffset, source.byteOffset + source.byteLength);
            const isBinary = source instanceof ArrayBuffer;
            if (!isBinary) source = String(source);
            family = String(family);
            const descriptors_ = [descriptors?.weight ?? "normal", descriptors?.style ?? "normal",
                descriptors?.stretch ?? "normal", descriptors?.unicodeRange ?? "U+0-10FFFF"].map(String);
            const id = native("fontFaceCreate", family, source, ...descriptors_);
            if (id === null) throw new DOMException("Invalid font descriptor or source", "SyntaxError");
            const [weight, style, stretch, unicodeRange] = descriptors_;
            let resolve, reject;
            const loaded = new Promise((success, failure) => { resolve = success; reject = failure; });
            fontRecords.set(this, { id, family, weight, style, stretch, unicodeRange,
                status: "unloaded", loaded, resolve, reject });
            if (isBinary) this.load();
        }
        get family() { return record(this, fontRecords).family; }
        get weight() { return record(this, fontRecords).weight; }
        get style() { return record(this, fontRecords).style; }
        get stretch() { return record(this, fontRecords).stretch; }
        get unicodeRange() { return record(this, fontRecords).unicodeRange; }
        get status() { return record(this, fontRecords).status; }
        get loaded() { return record(this, fontRecords).loaded; }
        load() {
            const state = record(this, fontRecords);
            if (state.status === "unloaded") {
                state.status = "loading";
                Promise.resolve().then(() => {
                    const error = native("fontFaceLoad", state.id);
                    if (error === null) {
                        state.status = "loaded";
                        state.resolve(this);
                    } else {
                        throw new DOMException("Unable to load the font", error);
                    }
                }).catch(error => {
                    state.status = "error";
                    state.reject(error);
                });
            }
            return state.loaded;
        }
    }

    class FontFaceSet {
        get size() { return record(this, fontSetRecords).size; }
        get ready() {
            const faces = [...record(this, fontSetRecords)].filter(face => face.status === "loading");
            return Promise.allSettled(faces.map(face => face.loaded)).then(() => this);
        }
        add(face) {
            const faces = record(this, fontSetRecords);
            const state = record(face, fontRecords);
            if (!faces.has(face)) {
                const error = native("fontFaceAdd", state.id);
                if (error !== null) throw new DOMException("Unable to register the font", error);
                faces.add(face);
            }
            return this;
        }
        has(face) { return record(this, fontSetRecords).has(face); }
        values() { return record(this, fontSetRecords).values(); }
        [Symbol.iterator]() { return record(this, fontSetRecords).values(); }
    }

    const fontSet = Object.create(FontFaceSet.prototype);
    fontSetRecords.set(fontSet, new Set());
    Object.defineProperty(document, "fonts", {
        get() {
            if (this !== document) throw new TypeError("Illegal invocation");
            return fontSet;
        }, configurable: true,
    });
    for (const [name, value] of Object.entries({ fetch, Response, FontFace, FontFaceSet })) {
        Object.defineProperty(globalThis, name, { value, configurable: true, writable: true });
    }
})
