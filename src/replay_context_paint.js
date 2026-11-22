(function (native, pixelRatio) {
    const definitions = new Map();
    const filters = new WeakMap();
    const styleValueText = new WeakMap();
    const stringify = JSON.stringify;
    const parse = JSON.parse;
    const canvasPrototype = Object.create(null);
    let activeCanvas;

    function canvasCall(receiver, ...args) {
        if (activeCanvas !== undefined && receiver === activeCanvas) return native(...args);
    }

    class CanvasFilter {
        constructor(primitives) {
            const result = native("filter", stringify(Array.from(primitives, members =>
                Object.entries(members).map(([key, value]) => [key, String(value)]))));
            if (result === null) throw new TypeError("Unsupported canvas filter");
            filters.set(this, result);
        }
    }

    for (const [name, count] of Object.entries({
        fillRect: 4, clearRect: 4, strokeRect: 4, beginPath: 0, closePath: 0,
        moveTo: 2, lineTo: 2, rect: 4, fill: 0, stroke: 0, clip: 0,
        save: 0, restore: 0, translate: 2, scale: 2, rotate: 1,
        transform: 6, setTransform: 6, resetTransform: 0, reset: 0
    })) {
        Object.defineProperty(canvasPrototype, name, {
            value(...args) {
                if (args.length < count) throw new TypeError("Too few arguments");
                const values = args.slice(0, count).map(Number);
                if (values.every(Number.isFinite)) canvasCall(this, name, ...values);
            }
        });
    }

    for (const [name, convert] of Object.entries({
        fillStyle: String, strokeStyle: String, lineWidth: Number, globalAlpha: Number,
        globalCompositeOperation: String, imageSmoothingEnabled: Boolean,
        imageSmoothingQuality: String, shadowColor: String, shadowBlur: Number,
        shadowOffsetX: Number, shadowOffsetY: Number, filter: value => filters.get(value) ?? String(value)
    })) {
        const suffix = name[0].toUpperCase() + name.slice(1);
        Object.defineProperty(canvasPrototype, name, {
            get() { return canvasCall(this, "get" + suffix); },
            set(value) { canvasCall(this, "set" + suffix, convert(value)); }
        });
    }

    function registerPaint(name, constructor) {
        name = String(name);
        if (typeof constructor !== "function" || typeof constructor.prototype?.paint !== "function") {
            throw new TypeError("Expected a paint constructor");
        }
        const properties = Array.from(constructor.inputProperties ?? [], String);
        const args = Array.from(constructor.inputArguments ?? [], String);
        const alpha = constructor.contextOptions?.alpha === undefined || Boolean(constructor.contextOptions.alpha);
        const error = native("register", name, stringify({ properties, arguments: args, alpha }));
        if (error === "TypeError") throw new TypeError("Invalid paint registration");
        if (error !== null) {
            const exception = new Error("Invalid paint registration");
            exception.name = error;
            throw exception;
        }
        definitions.set(name, { constructor, paint: constructor.prototype.paint });
    }

    class CSSStyleValue {
        constructor() { throw new TypeError("Illegal constructor"); }
        toString() {
            const text = styleValueText.get(this);
            if (text === undefined) throw new TypeError("Illegal invocation");
            return text;
        }
    }
    class CSSKeywordValue extends CSSStyleValue {}
    class CSSImageValue extends CSSStyleValue {}
    class CSSUnparsedValue extends CSSStyleValue {}
    class CSSTransformValue extends CSSStyleValue {}
    class CSSNumericValue extends CSSStyleValue {}
    class CSSUnitValue extends CSSNumericValue {}
    class CSSMathValue extends CSSNumericValue {}
    class CSSMathSum extends CSSMathValue {}
    class CSSMathProduct extends CSSMathValue {}
    const styleValueClasses = {
        __proto__: null, CSSStyleValue, CSSKeywordValue, CSSImageValue, CSSUnparsedValue,
        CSSTransformValue, CSSUnitValue, CSSMathSum, CSSMathProduct
    };

    function typed([kind, text]) {
        const value = Object.create((styleValueClasses[kind] ?? CSSStyleValue).prototype);
        styleValueText.set(value, text);
        if (kind === "CSSKeywordValue") value.value = text;
        if (kind === "CSSUnitValue") {
            const parts = /^([+-]?(?:\d+(?:\.\d+)?|\.\d+))([%\w]*)$/.exec(text);
            if (parts) {
                value.value = Number(parts[1]);
                value.unit = parts[2] === "%" ? "percent" : parts[2] || "number";
            }
        }
        return value;
    }

    Object.defineProperties(globalThis, {
        registerPaint: { value: registerPaint, configurable: true, writable: true },
        devicePixelRatio: { value: pixelRatio, configurable: true },
        CanvasFilter: { value: CanvasFilter, configurable: true, writable: true },
        CSSStyleValue: { value: CSSStyleValue, configurable: true, writable: true }
    });

    function paint(name, width, height, metadata) {
        const definition = definitions.get(name);
        if (!definition) throw new TypeError("Paint definition is unavailable");
        if (!definition.instance) definition.instance = new definition.constructor();
        const { properties, arguments: args } = parse(metadata);
        const styles = new Map(properties.map(([name, values]) => [name, values.map(typed)]));
        const styleMap = {
            get size() { return styles.size; },
            get(name) { return styles.get(String(name))?.[0]; },
            getAll(name) { return styles.get(String(name))?.slice() ?? []; },
            has(name) { return styles.has(String(name)); },
            *entries() { for (const [name, values] of styles) yield [name, values.slice()]; },
            keys() { return styles.keys(); },
            *values() { for (const values of styles.values()) yield values.slice(); },
            [Symbol.iterator]() { return this.entries(); },
            forEach(callback, thisArg) {
                if (typeof callback !== "function") throw new TypeError("Expected a callback");
                for (const [name, values] of this.entries()) callback.call(thisArg, values, name, this);
            }
        };
        activeCanvas = Object.create(canvasPrototype);
        definition.paint.call(definition.instance, activeCanvas, { width, height },
            styleMap, args.map(value => value === null ? undefined : typed(value)));
    }

    function finishPaint() {
        activeCanvas = undefined;
    }

    return { paint, finishPaint };
})
