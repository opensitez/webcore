(function (native, onloadSource, svgOnloadSource) {
    const nodes = new Map();
    const nodeIds = new WeakMap();
    const detachedOwners = new WeakMap();
    const svgOffsets = new WeakMap();
    const svgBoxes = new WeakMap();
    const svgAnimatedTransformLists = new WeakMap();
    const svgObjectDocuments = new WeakMap();
    const svgObjectRoots = new WeakMap();
    const svgClipPathUnits = new WeakMap();
    const svgEnumerations = new WeakMap();
    const svgTransformListPairs = new WeakMap();
    const svgTransformLists = new WeakMap();
    const svgTransformItems = new WeakMap();
    const tokenLists = new WeakMap();
    const classLists = new WeakMap();
    const datasets = new WeakMap();
    const styles = new WeakMap();
    const create = Object.create;
    const string = String;
    const number = Number;
    const indirectEval = eval;
    const apply = Reflect.apply;
    const mapGet = Map.prototype.get;
    const mapSet = Map.prototype.set;
    const has = Reflect.has;
    const get = Reflect.get;
    let computedStyleLonghands;

    function domString(value) {
        if (typeof value === "symbol") throw new TypeError("Cannot convert a Symbol to a string");
        return string(value);
    }

    function identity(receiver, identities) {
        const id = identities.get(receiver);
        if (id === undefined) throw new TypeError("Illegal invocation");
        return id;
    }

    function tokens(values) {
        const strings = values.map(domString);
        for (const token of strings) {
            if (token === "" || /[ \t\n\f\r]/.test(token)) throw new TypeError("Invalid class token");
        }
        return strings;
    }

    function classListOperation(owner, action, ...values) {
        return iframeNodeState.has(owner) ? iframeNode(owner, action, ...values) :
            native(action, identity(owner, nodeIds), ...values);
    }

    const tokenListPrototype = {
        add(...values) {
            const owner = identity(this, tokenLists);
            for (const token of tokens(values)) classListOperation(owner, "classAdd", token);
        },
        remove(...values) {
            const owner = identity(this, tokenLists);
            for (const token of tokens(values)) classListOperation(owner, "classRemove", token);
        },
        contains(value) {
            return classListOperation(identity(this, tokenLists), "classContains", domString(value));
        },
        replace(value, replacement) {
            const owner = identity(this, tokenLists);
            requireWritableSvgUseNode(owner);
            if (arguments.length < 2) throw new TypeError("Expected two class tokens");
            const result = classListOperation(owner, "classReplace", domString(value), domString(replacement));
            if (typeof result === "string") throw new DOMException("Invalid class token", result);
            return result;
        },
        toggle(value, force) {
            const owner = identity(this, tokenLists);
            if (arguments.length === 0) throw new TypeError("Expected a class token");
            const [token] = tokens([value]);
            const present = classListOperation(owner, "classContains", token);
            const keep = arguments.length > 1 ? Boolean(force) : !present;
            if (keep !== present) classListOperation(owner, keep ? "classAdd" : "classRemove", token);
            return keep;
        }
    };

    function styleDeclaration(id, computed, pseudo, ruleStyle, owner = null) {
        function computedNames() {
            const custom = native("computedStyleCustomNames", id, pseudo);
            if (custom === null) return [];
            const longhands = computedStyleLonghands ??= native("computedStyleLonghands");
            return custom.length === 0 ? longhands : longhands.concat(custom);
        }
        const members = {
            getPropertyValue(name) {
                if (ruleStyle !== undefined) return ruleStyle("get", domString(name));
                return computed && pseudo !== "" ?
                    native("computedStyleGet", id, domString(name), pseudo) :
                    native(computed ? "computedStyleGet" : "inlineStyleGet", id, domString(name));
            },
            getPropertyPriority(name) {
                if (ruleStyle !== undefined) return ruleStyle("priority", domString(name));
                return computed ? "" : native("inlineStylePriority", id, domString(name));
            },
            item(index) {
                index = number(index) >>> 0;
                if (ruleStyle !== undefined) return ruleStyle("item", domString(index));
                return computed ? computedNames()[index] ?? "" : native("inlineStyleItem", id, index);
            },
            setProperty(name, value, priority = "") {
                if (computed) throw new TypeError("Computed style is read-only");
                name = domString(name);
                value = value === null ? "" : domString(value);
                priority = priority === null ? "" : domString(priority);
                if (value !== "" && priority !== "" && priority.toLowerCase() !== "important") return;
                if (ruleStyle === undefined) {
                    native("inlineStyleSet", id, name, value !== "" && priority !== "" ? value + " !important" : value);
                } else {
                    ruleStyle("set", name, value, priority);
                }
            },
            removeProperty(name) {
                if (computed) throw new TypeError("Computed style is read-only");
                if (ruleStyle !== undefined) return ruleStyle("remove", domString(name));
                return native("inlineStyleRemove", id, domString(name));
            },
            get parentRule() { return owner; },
            get length() { return ruleStyle !== undefined ? ruleStyle("length") : computed ? computedNames().length : native("inlineStyleLength", id); },
            get cssText() {
                if (ruleStyle !== undefined) return ruleStyle("text");
                return computed ? "" : native("inlineStyleText", id);
            },
            set cssText(value) {
                if (computed) throw new TypeError("Computed style is read-only");
                if (ruleStyle !== undefined) {
                    ruleStyle("setText", "", domString(value));
                } else {
                    native("setStyleText", id, domString(value));
                }
            }
        };
        Object.defineProperty(members, Symbol.iterator, {
            value: Array.prototype.values, configurable: true, writable: true,
        });
        function propertyName(name) {
            if (name === "cssFloat") return "float";
            if (name.startsWith("--")) return name;
            return name.replace(/[A-Z]/g, char => "-" + char.toLowerCase());
        }
        function isIndex(key) {
            return /^(0|[1-9][0-9]*)$/.test(key) && number(key) < 0xFFFFFFFF;
        }
        return new Proxy(members, {
            get(target, key, receiver) {
                if (typeof key !== "string" || Reflect.has(target, key)) return Reflect.get(target, key, receiver);
                if (isIndex(key)) return target.item(number(key)) || undefined;
                return target.getPropertyValue(propertyName(key));
            },
            has(target, key) {
                if (has(target, key)) return true;
                if (typeof key !== "string") return false;
                if (isIndex(key)) return target.item(number(key)) !== "";
                return !key.startsWith("--") && native("cssPropertyKnown", propertyName(key));
            },
            set(target, key, value, receiver) {
                if (typeof key !== "string" || Reflect.has(target, key)) return Reflect.set(target, key, value, receiver);
                target.setProperty(propertyName(key), value);
                return true;
            }
        });
    }

    function scrollCoordinate(value) {
        const coordinate = number(value);
        return Number.isFinite(coordinate) ? coordinate : 0;
    }

    function scroll(operation, target, args) {
        if (args.length > 1) {
            return native(operation, target, scrollCoordinate(args[0]), scrollCoordinate(args[1]), "auto");
        }
        const options = args[0];
        if (options != null && typeof options !== "object" && typeof options !== "function") {
            throw new TypeError("Expected scroll options");
        }
        const behavior = options?.behavior === undefined ? "auto" : domString(options.behavior);
        if (behavior !== "auto" && behavior !== "smooth" && behavior !== "instant") {
            throw new TypeError("Invalid scroll behavior");
        }
        const left = options?.left;
        const top = options?.top;
        return native(operation, target, left === undefined ? null : scrollCoordinate(left),
            top === undefined ? null : scrollCoordinate(top), behavior);
    }

    let mainDocumentId;
    function documentId() {
        if (mainDocumentId === undefined) {
            mainDocumentId = native("documentNode");
            nodeIds.set(document, mainDocumentId);
        }
        return mainDocumentId;
    }
    function requireValidNodeInsertion(parent, child, reference) {
        const error = native("nodeInsertionError", parent, child, reference);
        if (error !== null) throw new DOMException("Cannot insert this node", error);
    }
    function domNodeHandle(value) {
        if (value === document) return documentId();
        if (detachedDocuments.has(value)) return null;
        return identity(value, nodeIds);
    }
    function treeRoot(node, composed) {
        const id = domNodeHandle(node);
        if (id === null || node === document) return node;
        const root = wrapNode(native("getRootNode", id, composed));
        const owner = detachedOwners.get(root);
        return owner?.documentElement === root ? owner : root;
    }
    // DOM permits an implementation-defined, consistent ordering between disconnected trees.
    const treeOrder = new WeakMap();
    let nextTreeOrder = 0;
    function orderOf(root) {
        if (!treeOrder.has(root)) treeOrder.set(root, ++nextTreeOrder);
        return treeOrder.get(root);
    }
    function documentChildren(node) {
        if (node === document) return native("childNodes", documentId()).map(wrapNode);
        return node.documentElement === null ? [] : [node.documentElement];
    }
    function siblingNode(node, next) {
        const id = domNodeHandle(node);
        return id === null ? null : wrapNode(native("nodeSibling", id, next));
    }
    const eventTargets = new WeakSet();
    class EventTarget {
        constructor() { eventTargets.add(this); }
        addEventListener(type, callback, options) {
            if (changeIframeListener(this, type, callback, options, true)) return;
            requireEventTarget(this);
            addListener(this, type, callback, options);
        }
        removeEventListener(type, callback, options) {
            if (changeIframeListener(this, type, callback, options, false)) return;
            requireEventTarget(this);
            removeListener(this, type, callback, options);
        }
        dispatchEvent(event) {
            requireEventTarget(this);
            const state = identity(event, eventStates);
            if (state.eventPhase !== 0) throw new DOMException("Event is being dispatched", "InvalidStateError");
            state.isTrusted = false;
            const ancestors = [];
            if (nodeIds.has(this) || this === document || detachedDocuments.has(this)) {
                let current = this.parentNode;
                while (current != null) { ancestors.push(current); current = current.parentNode; }
                if (this === document || ancestors.at(-1) === document) ancestors.push(window);
            }
            dispatch(state.type, this, event, ancestors);
            return !state.defaultPrevented;
        }
    }
    function requireEventTarget(value) {
        if (!eventTargets.has(value) && !nodeIds.has(value) && value !== document &&
            value !== window && !detachedDocuments.has(value)) throw new TypeError("Illegal invocation");
    }
    class Node extends EventTarget {
        constructor() { throw new TypeError("Illegal constructor"); }
        getRootNode(options = {}) {
            return treeRoot(this, Boolean(options?.composed));
        }
        get nodeValue() {
            const id = domNodeHandle(this);
            return id === null ? null : native("nodeValue", id);
        }
        set nodeValue(value) {
            const id = domNodeHandle(this);
            const data = value == null ? "" : domString(value);
            if (id !== null) native("setNodeValue", id, data);
        }
        hasChildNodes() {
            const id = domNodeHandle(this);
            return id === null ? this.documentElement !== null : native("hasChildNodes", id);
        }
        normalize() {
            const id = domNodeHandle(this);
            if (id !== null) native("normalizeNode", id);
            else this.documentElement?.normalize();
        }
        isSameNode(other) {
            domNodeHandle(this);
            if (!arguments.length) throw new TypeError("Expected a Node argument");
            if (other != null) domNodeHandle(other);
            return this === other;
        }
        isEqualNode(other) {
            const id = domNodeHandle(this);
            if (!arguments.length) throw new TypeError("Expected a Node argument");
            if (other == null) return false;
            const otherId = domNodeHandle(other);
            if (this === other) return true;
            const leftDocument = this === document || id === null;
            const rightDocument = other === document || otherId === null;
            if (leftDocument !== rightDocument) return false;
            if (!leftDocument) return native("isEqualNode", id, otherId);
            const left = documentChildren(this), right = documentChildren(other);
            return left.length === right.length && left.every((node, i) => node.isEqualNode(right[i]));
        }
        compareDocumentPosition(other) {
            const id = domNodeHandle(this), otherId = domNodeHandle(other);
            if (this === other) return 0;
            if (id !== null && otherId !== null) return native("compareDocumentPosition", id, otherId);
            const a = treeRoot(this, false), b = treeRoot(other, false);
            if (a !== b) return 33 | (orderOf(a) < orderOf(b) ? 4 : 2);
            return id === null ? 20 : 10;
        }
        contains(other) {
            domNodeHandle(this);
            if (!arguments.length) throw new TypeError("Expected a Node argument");
            return other != null && (this === other || (this.compareDocumentPosition(other) & 16) !== 0);
        }
    }
    class Element extends Node {
        setPointerCapture(pointerId) {
            if (arguments.length === 0) throw new TypeError("Expected a pointer ID");
            changeElementPointerCapture(this, "set", pointerId);
        }
        releasePointerCapture(pointerId) {
            if (arguments.length === 0) throw new TypeError("Expected a pointer ID");
            changeElementPointerCapture(this, "release", pointerId);
        }
        hasPointerCapture(pointerId) {
            if (arguments.length === 0) throw new TypeError("Expected a pointer ID");
            return changeElementPointerCapture(this, "has", pointerId);
        }
    }
    const customElementConstruction = [];
    const activeElementClicks = new WeakSet();
    class HTMLElement extends Element {
        constructor() {
            const item = customElementConstruction.at(-1);
            if (item === undefined || item.constructor !== new.target || item.used) {
                throw new TypeError("Illegal constructor");
            }
            item.used = true;
            Object.setPrototypeOf(item.element, item.prototype);
            return item.element;
        }
        click() {
            if (!(this instanceof HTMLElement)) throw new TypeError("Illegal invocation");
            const id = identity(this, nodeIds);
            if (activeElementClicks.has(this) || native("elementClickDisabled", id)) return;
            activeElementClicks.add(this);
            try {
                const event = new Event("click", { bubbles: true, cancelable: true, composed: true });
                try {
                    apply(EventTarget.prototype.dispatchEvent, this, [event]);
                } finally {
                    if (!event.defaultPrevented) native("activateClickedElement", id);
                }
            } finally {
                activeElementClicks.delete(this);
            }
        }
        get innerText() { return native("getInnerText", identity(this, nodeIds)); }
        set innerText(value) {
            native("setInnerText", identity(this, nodeIds), value === null ? "" : domString(value));
        }
        get isContentEditable() {
            if (iframeNodeState.has(this)) return iframeNode(this, "isContentEditable");
            if (!(this instanceof HTMLElement)) throw new TypeError("Illegal invocation");
            return native("isContentEditable", identity(this, nodeIds));
        }
    }
    const customElementDefinitions = new Map();
    const customElementConstructors = new WeakSet();
    const customElementUpgraded = new WeakSet();
    const customElementRegistryToken = {};
    const customElementCallbacks = {
        connected: "connectedCallback",
        disconnected: "disconnectedCallback",
        attribute: "attributeChangedCallback",
    };

    class CustomElementRegistry {
        constructor(token) {
            if (token !== customElementRegistryToken) throw new TypeError("Illegal constructor");
        }
        define(name, constructor, options = undefined) {
            if (this !== customElements || arguments.length < 2) throw new TypeError("Illegal invocation");
            name = domString(name);
            if (typeof constructor !== "function") throw new TypeError("Expected a custom element constructor");
            Reflect.construct(Object, [], constructor);
            if (options?.extends !== undefined) {
                throw new DOMException("Customized built-in elements are unavailable", "NotSupportedError");
            }
            if (customElementDefinitions.has(name) || customElementConstructors.has(constructor)) {
                throw new DOMException("Custom element already defined", "NotSupportedError");
            }
            const prototype = constructor.prototype;
            if (prototype === null || (typeof prototype !== "object" && typeof prototype !== "function")) {
                throw new TypeError("Expected an element prototype");
            }
            const callbacks = {};
            for (const [phase, property] of Object.entries(customElementCallbacks)) {
                const callback = prototype[property];
                if (callback !== undefined && typeof callback !== "function") {
                    throw new TypeError("Invalid custom element lifecycle callback");
                }
                callbacks[phase] = callback;
            }
            const attributes = callbacks.attribute === undefined ? undefined : constructor.observedAttributes;
            const observed = attributes === undefined ? [] : Array.from(attributes, domString);
            customElementDefinitions.set(name, { constructor, prototype, callbacks });
            customElementConstructors.add(constructor);
            const error = native("customElementDefine", name, ...observed);
            if (error !== null) {
                customElementDefinitions.delete(name);
                customElementConstructors.delete(constructor);
                throw new DOMException("Invalid custom element definition", error);
            }
        }
        get(name) {
            if (this !== customElements || !arguments.length) throw new TypeError("Illegal invocation");
            return customElementDefinitions.get(domString(name))?.constructor;
        }
        upgrade(root) {
            if (this !== customElements) throw new TypeError("Illegal invocation");
            native("customElementUpgrade", identity(root, nodeIds));
        }
    }

    const customElements = new CustomElementRegistry(customElementRegistryToken);

    function customElementReactions(reactions) {
        for (const [phase, id, name, ...args] of reactions) {
            const definition = customElementDefinitions.get(name);
            const element = wrapNode(id);
            try {
                if (phase === "upgrade") {
                    const previousPrototype = Object.getPrototypeOf(element);
                    const item = { ...definition, element, used: false };
                    customElementConstruction.push(item);
                    try {
                        const result = Reflect.construct(definition.constructor, []);
                        if (result !== element || !item.used) throw new TypeError("Incorrect custom element result");
                        native("customElementComplete", id);
                        customElementUpgraded.add(element);
                    } catch (error) {
                        Object.setPrototypeOf(element, previousPrototype);
                        throw error;
                    } finally {
                        customElementConstruction.pop();
                    }
                } else if (customElementUpgraded.has(element)) {
                    const callback = definition.callbacks[phase];
                    if (callback !== undefined) apply(callback, element, args);
                }
            } catch (error) {
                queueMicrotask(() => { throw error; });
            }
        }
    }

    const pointCoordinates = new WeakMap();
    const pointMembers = ["x", "y", "z", "w"];

    function pointDictionaryValues(point) {
        if (point == null) return [0, 0, 0, 1];
        if (typeof point !== "object" && typeof point !== "function") {
            throw new TypeError("Expected a DOMPointInit dictionary");
        }
        const w = point.w;
        const wValue = w === undefined ? 1 : +w;
        const x = point.x;
        const xValue = x === undefined ? 0 : +x;
        const y = point.y;
        const yValue = y === undefined ? 0 : +y;
        const z = point.z;
        const zValue = z === undefined ? 0 : +z;
        return [xValue, yValue, zValue, wValue];
    }

    class DOMPointReadOnly {
        constructor(x = 0, y = 0, z = 0, w = 1) {
            pointCoordinates.set(this, [+x, +y, +z, +w]);
        }
        static fromPoint(point = {}) { return new DOMPointReadOnly(...pointDictionaryValues(point)); }
        toJSON() {
            const [x, y, z, w] = identity(this, pointCoordinates);
            return {x, y, z, w};
        }
    }
    class DOMPoint extends DOMPointReadOnly {
        static fromPoint(point = {}) { return new DOMPoint(...pointDictionaryValues(point)); }
    }
    function defineGeometryCoordinates(readonly, mutable, coordinates, members) {
        for (const [index, name] of members.entries()) {
            const get = function() { return identity(this, coordinates)[index]; };
            Object.defineProperty(readonly, name, {get, configurable: true, enumerable: true});
            Object.defineProperty(mutable, name, {get, configurable: true, enumerable: true,
                set(value) { identity(this, coordinates)[index] = +value; }});
        }
    }
    defineGeometryCoordinates(DOMPointReadOnly.prototype, DOMPoint.prototype, pointCoordinates, pointMembers);

    const rectCoordinates = new WeakMap();
    const rectMembers = ["x", "y", "width", "height"];

    function rectDictionaryValues(rect) {
        if (rect == null) return [0, 0, 0, 0];
        if (typeof rect !== "object" && typeof rect !== "function") {
            throw new TypeError("Expected a DOMRectInit dictionary");
        }
        const height = rect.height;
        const heightValue = height === undefined ? 0 : +height;
        const width = rect.width;
        const widthValue = width === undefined ? 0 : +width;
        const x = rect.x;
        const xValue = x === undefined ? 0 : +x;
        const y = rect.y;
        const yValue = y === undefined ? 0 : +y;
        return [xValue, yValue, widthValue, heightValue];
    }

    class DOMRectReadOnly {
        constructor(x = 0, y = 0, width = 0, height = 0) {
            rectCoordinates.set(this, [+x, +y, +width, +height]);
        }
        static fromRect(rect = {}) { return new DOMRectReadOnly(...rectDictionaryValues(rect)); }
        get top() {
            const [, y, , height] = identity(this, rectCoordinates);
            return Math.min(y, y + height);
        }
        get right() {
            const [x, , width] = identity(this, rectCoordinates);
            return Math.max(x, x + width);
        }
        get bottom() {
            const [, y, , height] = identity(this, rectCoordinates);
            return Math.max(y, y + height);
        }
        get left() {
            const [x, , width] = identity(this, rectCoordinates);
            return Math.min(x, x + width);
        }
        toJSON() {
            const [x, y, width, height] = identity(this, rectCoordinates);
            return {x, y, width, height, top: Math.min(y, y + height), right: Math.max(x, x + width),
                bottom: Math.max(y, y + height), left: Math.min(x, x + width)};
        }
    }
    class DOMRect extends DOMRectReadOnly {
        static fromRect(rect = {}) { return new DOMRect(...rectDictionaryValues(rect)); }
    }
    defineGeometryCoordinates(DOMRectReadOnly.prototype, DOMRect.prototype, rectCoordinates, rectMembers);
    for (const name of ["top", "right", "bottom", "left"]) {
        const descriptor = Object.getOwnPropertyDescriptor(DOMRectReadOnly.prototype, name);
        Object.defineProperty(DOMRectReadOnly.prototype, name, {...descriptor, enumerable: true});
    }

    const rectLists = new WeakMap();
    class DOMRectList {
        constructor() { throw new TypeError("Illegal constructor"); }
        get length() { return identity(this, rectLists).length; }
        item(index) {
            if (arguments.length === 0) throw new TypeError("Expected a rectangle index");
            return identity(this, rectLists)[+index >>> 0] ?? null;
        }
        [Symbol.iterator]() { return identity(this, rectLists).values(); }
    }
    Object.defineProperty(DOMRectList.prototype, Symbol.toStringTag, {value: "DOMRectList", configurable: true});

    function wrapRectList(rectangles) {
        const list = create(DOMRectList.prototype);
        const rects = rectangles.map(rect => new DOMRect(...rect));
        rectLists.set(list, rects);
        rects.forEach((rect, index) => Object.defineProperty(list, index, {value: rect, enumerable: true}));
        return list;
    }

    class MathMLElement extends Element {
        constructor() { throw new TypeError("Illegal constructor"); }
    }
    const matrixStates = new WeakMap();
    const identityMatrix = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1];
    const matrixMembers = ["m11", "m12", "m13", "m14", "m21", "m22", "m23", "m24",
        "m31", "m32", "m33", "m34", "m41", "m42", "m43", "m44"];
    const affineMembers = ["a", "b", "c", "d", "e", "f"];
    const affineIndices = [0, 1, 4, 5, 12, 13];

    function domMatrixState(init) {
        if (init === undefined) return {is2D: true, values: identityMatrix.slice()};
        if (init !== null && (typeof init === "object" || typeof init === "function")) {
            const iterator = init[Symbol.iterator];
            if (iterator != null) {
                const sequence = Array.from({[Symbol.iterator]: () => apply(iterator, init, [])}, value => +value);
                if (sequence.length === 16) return {is2D: false, values: sequence};
                if (sequence.length !== 6) throw new TypeError("Expected 6 or 16 matrix members");
                const values = identityMatrix.slice();
                affineIndices.forEach((index, column) => { values[index] = sequence[column]; });
                return {is2D: true, values};
            }
        }
        const parsed = native("parseGeometryMatrix", domString(init));
        if (parsed === null) throw new DOMException("Invalid transform list", "SyntaxError");
        const [is2D, ...values] = parsed;
        return {is2D, values};
    }

    class DOMMatrixReadOnly {
        constructor(init = undefined) { matrixStates.set(this, domMatrixState(init)); }
        get is2D() { return identity(this, matrixStates).is2D; }
        get isIdentity() {
            return identity(this, matrixStates).values.every((value, index) => value === identityMatrix[index]);
        }
        toString() {
            const {is2D, values} = identity(this, matrixStates);
            if (!values.every(Number.isFinite)) throw new DOMException("Non-finite matrix", "InvalidStateError");
            return is2D ? `matrix(${affineIndices.map(index => values[index]).join(", ")})`
                : `matrix3d(${values.join(", ")})`;
        }
    }
    class DOMMatrix extends DOMMatrixReadOnly {}
    function defineMatrixMember(name, index) {
        const get = function() { return identity(this, matrixStates).values[index]; };
        Object.defineProperty(DOMMatrixReadOnly.prototype, name, {get, configurable: true, enumerable: true});
        Object.defineProperty(DOMMatrix.prototype, name, {get, configurable: true, enumerable: true, set(value) {
            const state = identity(this, matrixStates);
            const member = +value;
            state.values[index] = member;
            if (!affineIndices.includes(index) && member !== identityMatrix[index]) state.is2D = false;
        }});
    }
    matrixMembers.forEach(defineMatrixMember);
    affineMembers.forEach((name, index) => defineMatrixMember(name, affineIndices[index]));

    class SVGElement extends Element {}
    class SVGGraphicsElement extends SVGElement {
        get transform() { return svgAnimatedTransforms(this, SVGGraphicsElement, "transform"); }
    }
    class SVGGeometryElement extends SVGGraphicsElement {
        constructor() { throw new TypeError("Illegal constructor"); }
        getPointAtLength(distance) {
            if (!(this instanceof SVGGeometryElement) || !arguments.length) {
                throw new TypeError("Expected an SVG geometry element and distance");
            }
            const id = identity(this, nodeIds);
            const offset = Math.fround(+distance);
            if (!Number.isFinite(offset)) throw new TypeError("Expected a finite SVG distance");
            const point = native("svgPointAtLength", id, offset);
            if (point === null) throw new DOMException("Geometry is unavailable", "InvalidStateError");
            return new DOMPoint(point[0], point[1]);
        }
        isPointInFill(point = {}) { return svgGeometryContains(this, "svgIsPointInFill", point); }
        isPointInStroke(point = {}) { return svgGeometryContains(this, "svgIsPointInStroke", point); }
    }
    function svgGeometryContains(receiver, operation, point) {
        if (!(receiver instanceof SVGGeometryElement)) throw new TypeError("Illegal invocation");
        const id = identity(receiver, nodeIds);
        const [x, y] = pointDictionaryValues(point);
        if (!Number.isFinite(x) || !Number.isFinite(y)) return false;
        const inside = native(operation, id, x, y);
        if (inside === null) throw new DOMException("Geometry is unavailable", "InvalidStateError");
        return inside;
    }
    class SVGSVGElement extends SVGGraphicsElement {
        constructor() { throw new TypeError("Illegal constructor"); }
        createSVGPoint() {
            if (!(this instanceof SVGSVGElement)) throw new TypeError("Illegal invocation");
            identity(this, nodeIds);
            return new DOMPoint();
        }
        createSVGRect() {
            if (!(this instanceof SVGSVGElement)) throw new TypeError("Illegal invocation");
            identity(this, nodeIds);
            return new DOMRect();
        }
    }
    class SVGClipPathElement extends SVGElement {
        get transform() { return svgAnimatedTransforms(this, SVGClipPathElement, "transform"); }
        get clipPathUnits() {
            const id = identity(this, nodeIds);
            if (!(this instanceof SVGClipPathElement)) throw new TypeError("Illegal invocation");
            let units = svgClipPathUnits.get(this);
            if (units === undefined) {
                units = create(SVGAnimatedEnumeration.prototype);
                svgEnumerations.set(units, {owner: this, id, attribute: "clipPathUnits",
                    keywords: [undefined, "userSpaceOnUse", "objectBoundingBox"], initial: 1});
                svgClipPathUnits.set(this, units);
            }
            return units;
        }
    }
    class SVGAnimatedEnumeration {
        constructor() { throw new TypeError("Illegal constructor"); }
        get baseVal() { return svgEnumerationValue(this); }
        set baseVal(value) {
            const {owner, id, attribute, keywords} = identity(this, svgEnumerations);
            const keyword = keywords[(+value) & 0xffff];
            if (keyword === undefined) throw new TypeError("Invalid SVG enumerated value");
            requireWritableSvgUseNode(owner);
            native("setAttribute", id, attribute, keyword);
        }
        get animVal() { return svgEnumerationValue(this); }
    }
    function svgEnumerationValue(enumeration) {
        const {id, attribute, keywords, initial} = identity(enumeration, svgEnumerations);
        const keyword = native("getAttribute", id, attribute)?.trim();
        const value = keyword === undefined ? -1 : keywords.indexOf(keyword);
        return value > 0 ? value : initial;
    }
    class SVGPatternElement extends SVGElement {
        get patternTransform() { return svgAnimatedTransforms(this, SVGPatternElement, "patternTransform"); }
    }
    class SVGGradientElement extends SVGElement {
        get gradientTransform() { return svgAnimatedTransforms(this, SVGGradientElement, "gradientTransform"); }
    }
    class SVGAnimatedTransformList {
        constructor() { throw new TypeError("Illegal constructor"); }
        get baseVal() { return identity(this, svgTransformListPairs).base; }
        get animVal() { return identity(this, svgTransformListPairs).animated; }
    }
    class SVGTransformList {
        constructor() { throw new TypeError("Illegal constructor"); }
        get length() { return syncSvgTransformList(this).items.length; }
        get numberOfItems() { return syncSvgTransformList(this).items.length; }
        getItem(index) {
            return svgTransformItemAt(syncSvgTransformList(this), arguments.length, index);
        }
        clear() {
            const state = writableSvgTransformList(this);
            native("removeAttribute", state.id, state.attribute);
            syncSvgTransformAttribute(state.node, state.attribute);
        }
        removeItem(index) {
            const state = writableSvgTransformList(this);
            const item = svgTransformItemAt(state, arguments.length, index);
            const remaining = state.items.filter(candidate => candidate !== item);
            const source = remaining.map(candidate => svgTransformItems.get(candidate).data[2]).join(" ");
            if (remaining.length === 0) native("removeAttribute", state.id, state.attribute);
            else native("setAttribute", state.id, state.attribute, source);
            svgTransformItems.get(item).list = null;
            state.items = remaining;
            state.source = remaining.length === 0 ? null : source;
            syncSvgTransformAttribute(state.node, state.attribute);
            return item;
        }
    }
    class SVGTransform {
        constructor() { throw new TypeError("Illegal constructor"); }
        get type() { return svgTransformData(this).data[0]; }
        get angle() { return svgTransformData(this).data[1]; }
        get matrix() { return svgTransformData(this).matrix; }
    }

    function svgAnimatedTransforms(node, ownerType, attribute) {
        const id = identity(node, nodeIds);
        if (!(node instanceof ownerType)) throw new TypeError("Illegal invocation");
        let animated = svgAnimatedTransformLists.get(node);
        if (animated === undefined) {
            animated = create(SVGAnimatedTransformList.prototype);
            const base = create(SVGTransformList.prototype);
            const peer = create(SVGTransformList.prototype);
            for (const [list, readOnly] of [[base, false], [peer, true]]) {
                svgTransformLists.set(list, {node, id, attribute, readOnly, source: undefined, items: []});
            }
            svgTransformListPairs.set(animated, {base, animated: peer});
            svgAnimatedTransformLists.set(node, animated);
        }
        return animated;
    }

    function syncSvgTransformAttribute(node, attribute) {
        const wrapper = svgAnimatedTransformLists.get(node);
        if (wrapper === undefined) return;
        const {base, animated} = svgTransformListPairs.get(wrapper);
        if (svgTransformLists.get(base).attribute !== attribute) return;
        syncSvgTransformList(base);
        syncSvgTransformList(animated);
    }

    function syncSvgTransformList(list) {
        const state = identity(list, svgTransformLists);
        const source = native("getAttribute", state.id, state.attribute);
        if (source === state.source) return state;
        const components = source === null ? [] : native("svgTransformList", source);
        for (const item of state.items.slice(components.length)) svgTransformItems.get(item).list = null;
        state.items.length = components.length;
        for (let index = 0; index < components.length; index++) {
            let item = state.items[index];
            if (item === undefined) {
                item = create(SVGTransform.prototype);
                const matrix = {};
                for (const [component, key] of ["a", "b", "c", "d", "e", "f"].entries()) {
                    const owner = item;
                    Object.defineProperty(matrix, key, {
                        get() { return svgTransformData(owner).data[component + 3]; },
                        enumerable: true
                    });
                }
                svgTransformItems.set(item, {list, matrix, data: components[index]});
                state.items[index] = item;
            } else {
                svgTransformItems.get(item).data = components[index];
            }
        }
        state.source = source;
        return state;
    }

    function svgTransformData(item) {
        const data = identity(item, svgTransformItems);
        if (data.list !== null) syncSvgTransformList(data.list);
        return data;
    }

    function writableSvgTransformList(list) {
        const state = syncSvgTransformList(list);
        if (state.readOnly) throw new DOMException("Read only", "NoModificationAllowedError");
        requireWritableSvgUseNode(state.node);
        return state;
    }

    function svgTransformItemAt(state, argumentCount, index) {
        if (argumentCount === 0) throw new TypeError("Expected a transform index");
        const item = state.items[number(index) >>> 0];
        if (item === undefined) throw new DOMException("Transform index is out of bounds", "IndexSizeError");
        return item;
    }

    const svgGeometryTags = new Set(["circle", "ellipse", "line", "path", "polygon", "polyline", "rect"]);
    const svgGraphicsTags = new Set(["a", "defs", "foreignObject", "g", "image",
        "switch", "symbol", "text", "textPath", "tspan", "use"]);
    const dialogIds = new WeakMap();
    function callDialog(receiver, operation, value) {
        const id = identity(receiver, dialogIds);
        requireWritableSvgUseNode(receiver);
        const error = native(operation, id, value === undefined ? null : domString(value));
        if (error !== null) throw new DOMException("Cannot show this dialog as modal", error);
    }

    class HTMLDialogElement extends HTMLElement {
        showModal() { callDialog(this, "dialogShowModal"); }
        close(returnValue = undefined) { callDialog(this, "dialogClose", returnValue); }
    }
    const detailsIds = new WeakMap();
    class HTMLDetailsElement extends HTMLElement {
        get open() { return native("getAttribute", identity(this, detailsIds), "open") !== null; }
        set open(value) {
            const id = identity(this, detailsIds);
            if (value) native("setAttribute", id, "open", "");
            else native("removeAttribute", id, "open");
        }
    }
    class HTMLCanvasElement extends HTMLElement {}
    class HTMLIFrameElement extends HTMLElement {}
    class HTMLImageElement extends HTMLElement {}
    const scriptIds = new WeakMap();
    const scriptBlockingLists = new WeakMap();
    const scriptTokenOwners = new WeakMap();

    function scriptBlockingCall(list, operation, ...args) {
        const result = native("scriptBlockingTokens", identity(list, scriptTokenOwners), operation, ...args);
        if ((result === "SyntaxError" || result === "InvalidCharacterError") && operation !== "value" &&
            operation !== "item") {
            throw new DOMException("Invalid blocking token", result);
        }
        return result;
    }

    class DOMTokenList {
        constructor(token, id) {
            if (token !== scriptTokenOwners) throw new TypeError("Illegal constructor");
            scriptTokenOwners.set(this, id);
        }
        get length() { return scriptBlockingCall(this, "length"); }
        item(index) { return scriptBlockingCall(this, "item", number(index) >>> 0); }
        get value() { return scriptBlockingCall(this, "value"); }
        set value(value) { scriptBlockingCall(this, "setValue", domString(value)); }
        toString() { return scriptBlockingCall(this, "value"); }
        contains(token) { return scriptBlockingCall(this, "contains", domString(token)); }
        supports(token) { return scriptBlockingCall(this, "supports", domString(token)); }
        add(...tokens) { scriptBlockingCall(this, "add", ...tokens.map(domString)); }
        remove(...tokens) { scriptBlockingCall(this, "remove", ...tokens.map(domString)); }
        replace(token, replacement) {
            return scriptBlockingCall(this, "replace", domString(token), domString(replacement));
        }
        toggle(token, force) {
            return scriptBlockingCall(this, "toggle", domString(token),
                arguments.length > 1 ? Boolean(force) : undefined);
        }
        [Symbol.iterator]() { return scriptBlockingCall(this, "values")[Symbol.iterator](); }
    }

    class HTMLScriptElement extends HTMLElement {
        get src() { return native("scriptSourceUrl", identity(this, scriptIds)); }
        set src(value) { native("setAttribute", identity(this, scriptIds), "src", toUSVString(value)); }
        get type() { return native("getAttribute", identity(this, scriptIds), "type") ?? ""; }
        set type(value) { native("setAttribute", identity(this, scriptIds), "type", domString(value)); }
        get blocking() {
            const id = identity(this, scriptIds);
            let list = scriptBlockingLists.get(this);
            if (list === undefined) {
                list = new DOMTokenList(scriptTokenOwners, id);
                scriptBlockingLists.set(this, list);
            }
            return list;
        }
        set blocking(value) { native("setAttribute", identity(this, scriptIds), "blocking", domString(value)); }
    }

    const linkIds = new WeakMap();
    class HTMLLinkElement extends HTMLElement {
        get rel() { return native("getAttribute", identity(this, linkIds), "rel") ?? ""; }
        set rel(value) { native("setAttribute", identity(this, linkIds), "rel", domString(value)); }
        get href() {
            const value = native("getAttribute", identity(this, linkIds), "href");
            if (value === null) return "";
            const page = native("windowURL");
            let base = page;
            const baseId = native("querySelector", "base[href]");
            if (baseId !== null) {
                try {
                    const parsed = parseUrl(native("getAttribute", baseId, "href"), page);
                    if (parsed.protocol !== "data:" && parsed.protocol !== "javascript:") base = parsed.href;
                } catch {}
            }
            try { return parseUrl(value, base).href; } catch { return toUSVString(value); }
        }
        set href(value) { native("setAttribute", identity(this, linkIds), "href", toUSVString(value)); }
    }
    function setControlSelectionRange(element, length, start, end, direction) {
        if (length < 2) throw new TypeError("Expected selection start and end");
        const id = identity(element, nodeIds);
        const result = native("setControlSelectionRange", id, (+start) >>> 0, (+end) >>> 0,
            direction === undefined ? null : domString(direction));
        if (result === undefined) throw new TypeError("Illegal invocation");
        if (result !== null) throw new DOMException("Selection does not apply to this input type", result);
    }
    class HTMLInputElement extends HTMLElement {
        get type() {
            const value = native("inputType", identity(this, nodeIds));
            if (value === undefined) throw new TypeError("Illegal invocation");
            return value;
        }
        set type(value) {
            const result = native("inputType", identity(this, nodeIds), domString(value));
            if (result === undefined) throw new TypeError("Illegal invocation");
        }
        get indeterminate() {
            const value = native("inputIndeterminate", identity(this, nodeIds));
            if (value === undefined) throw new TypeError("Illegal invocation");
            return value;
        }
        set indeterminate(value) {
            const result = native("inputIndeterminate", identity(this, nodeIds), !!value);
            if (result === undefined) throw new TypeError("Illegal invocation");
        }
        get value() {
            const value = native("inputValue", identity(this, nodeIds));
            if (value === undefined) throw new TypeError("Illegal invocation");
            return value;
        }
        set value(value) {
            const id = identity(this, nodeIds);
            const error = native("inputValue", id, value === null ? "" : domString(value));
            if (error === undefined) throw new TypeError("Illegal invocation");
            if (error !== null) throw new DOMException("File input value must be empty", error);
        }
        setSelectionRange(start, end, direction) {
            if (!(this instanceof HTMLInputElement)) throw new TypeError("Illegal invocation");
            setControlSelectionRange(this, arguments.length, start, end, direction);
        }
    }
    class HTMLTextAreaElement extends HTMLElement {
        setSelectionRange(start, end, direction) {
            if (!(this instanceof HTMLTextAreaElement)) throw new TypeError("Illegal invocation");
            setControlSelectionRange(this, arguments.length, start, end, direction);
        }
    }
    function Image(width = undefined, height = undefined) {
        if (new.target === undefined) throw new TypeError("Image requires new");
        const widthValue = width === undefined ? undefined : (+width) >>> 0;
        const heightValue = height === undefined ? undefined : (+height) >>> 0;
        const id = native("createElement", "img");
        if (widthValue !== undefined) native("setAttribute", id, "width", string(widthValue));
        if (heightValue !== undefined) native("setAttribute", id, "height", string(heightValue));
        return wrapNode(id);
    }
    Object.defineProperty(Image, "prototype", {value: HTMLImageElement.prototype, writable: false});
    class HTMLTemplateElement extends HTMLElement {
        get content() {
            const fragment = native("templateContent", identity(this, nodeIds));
            if (fragment === null) throw new TypeError("Illegal invocation");
            return wrapNode(fragment);
        }
    }
    class HTMLObjectElement extends HTMLElement {
        get contentDocument() {
            const handle = native("svgObjectDocumentRoot", identity(this, nodeIds));
            if (handle === null) return null;
            let childDocument = svgObjectDocuments.get(this);
            if (childDocument === undefined) {
                const root = create(EmbeddedSvgRoot.prototype);
                svgObjectRoots.set(root, handle);
                childDocument = new XMLDocument(detachedDocumentToken, root, "image/svg+xml");
                svgObjectDocuments.set(this, childDocument);
            }
            return childDocument;
        }
    }
    class EmbeddedSvgRoot extends SVGElement {
        get nodeType() { identity(this, svgObjectRoots); return 1; }
        get nodeName() { return this.localName; }
        get localName() { identity(this, svgObjectRoots); return "svg"; }
        get namespaceURI() { identity(this, svgObjectRoots); return "http://www.w3.org/2000/svg"; }
        get ownerDocument() { return identity(this, detachedOwners); }
        get parentNode() { return this.ownerDocument; }
        getAttribute(name) {
            return native("svgObjectRootGetAttribute", ...identity(this, svgObjectRoots), domString(name));
        }
        setAttribute(name, value) {
            native("svgObjectRootSetAttribute", ...identity(this, svgObjectRoots), domString(name), domString(value));
        }
        removeAttribute(name) {
            native("svgObjectRootRemoveAttribute", ...identity(this, svgObjectRoots), domString(name));
        }
        hasAttribute(name) { return this.getAttribute(name) !== null; }
    }
    class CharacterData extends Node {
        get data() { return native("characterData", identity(this, nodeIds)); }
        set data(value) { native("setCharacterData", identity(this, nodeIds), domString(value)); }
        get length() { return this.data.length; }
        appendData(data) {
            const id = identity(this, nodeIds);
            const kind = native("nodeType", id);
            if (kind !== 3 && kind !== 4 && kind !== 7 && kind !== 8) throw new TypeError("Illegal invocation");
            if (arguments.length === 0) throw new TypeError("Expected character data");
            native("appendCharacterData", id, domString(data));
        }
    }
    class Text extends CharacterData {
        constructor(data = "") { return document.createTextNode(domString(data)); }
    }
    class Comment extends CharacterData {
        constructor(data = "") { return document.createComment(domString(data)); }
    }
    class DocumentFragment extends Node {
        constructor() { return document.createDocumentFragment(); }
        getElementById(id) {
            if (!(this instanceof DocumentFragment)) throw new TypeError("Illegal invocation");
            const fragment = identity(this, nodeIds);
            if (arguments.length === 0) throw new TypeError("Expected an ID");
            return wrapNode(native("fragmentElementById", fragment, domString(id)));
        }
    }
    function writeParserMarkup(receiver, parts, newline) {
        if (receiver !== document) {
            if (!detachedDocuments.has(receiver) && !iframeDocumentState.has(receiver)) {
                throw new TypeError("Illegal invocation");
            }
            throw new DOMException("Document has no active parser insertion point", "InvalidStateError");
        }
        let markup = "";
        for (const part of parts) markup += domString(part);
        if (newline) markup += "\n";
        const error = native("parserWriteMarkup", markup);
        if (error !== null) throw new DOMException("Document has no active parser insertion point", error);
    }

    function isDocumentHidden(receiver) {
        if (receiver === document) return native("documentHidden");
        const frame = iframeDocumentState.get(receiver);
        if (frame !== undefined) return native("iframeNode", frame.generation, "documentHidden") !== false;
        identity(receiver, detachedDocuments);
        return true;
    }

    class Document extends Node {
        get hidden() { return isDocumentHidden(this); }
        get visibilityState() { return isDocumentHidden(this) ? "hidden" : "visible"; }
        elementsFromPoint(x, y) {
            const frame = iframeDocumentState.get(this);
            const detached = this !== document && frame === undefined;
            if (detached) identity(this, detachedDocuments);
            const px = hitTestCoordinate(x);
            const py = hitTestCoordinate(y);
            if (frame !== undefined) {
                return native("iframeHitTestAll", frame.generation, px, py).map(id => wrapIframeNode(this, id));
            }
            return detached ? [] : native("hitTestAll", px, py, null).map(wrapNode);
        }
        write(...parts) { writeParserMarkup(this, parts, false); }
        writeln(...parts) { writeParserMarkup(this, parts, true); }
        execCommand(command, _showUi = false, value = "") {
            const frame = iframeDocumentState.get(this);
            const detached = this === document || frame !== undefined ? null : identity(this, detachedDocuments);
            if (arguments.length === 0) throw new TypeError("Expected an editing command");
            const name = domString(command);
            const markup = domString(value);
            const result = frame !== undefined ? native("iframeNode", frame.generation, "execCommand", name, markup) :
                detached !== null ? (detached.mime === "text/html" ? false : "InvalidStateError") :
                native("execCommand", name, markup);
            if (typeof result === "string") throw new DOMException("Editing commands require an HTML document", result);
            return result === true;
        }
        get designMode() {
            if (this === document) return native("designMode");
            const frame = iframeDocumentState.get(this);
            if (frame !== undefined) return native("iframeNode", frame.generation, "designMode");
            return identity(this, detachedDocuments).designMode ? "on" : "off";
        }
        set designMode(value) {
            if (this === document) {
                native("setDesignMode", domString(value));
                return;
            }
            const frame = iframeDocumentState.get(this);
            if (frame !== undefined) {
                native("iframeNode", frame.generation, "setDesignMode", domString(value));
                return;
            }
            const state = identity(this, detachedDocuments);
            const mode = domString(value).toLowerCase();
            if (mode === "on" || mode === "off") state.designMode = mode === "on";
        }
        get defaultView() {
            if (this === document) return window;
            const frame = iframeDocumentState.get(this);
            if (frame !== undefined) return wrapWindow(native("iframeDocumentWindow", frame.generation));
            identity(this, detachedDocuments);
            return null;
        }
        constructor() {
            const instance = create(new.target.prototype);
            detachedDocuments.set(instance, {root: null, mime: "application/xml"});
            return instance;
        }
        get timeline() {
            if (this !== document && !iframeDocumentState.has(this)) identity(this, detachedDocuments);
            return timelineForDocument(this);
        }
        get currentScript() {
            if (this === document) return wrapNode(native("currentScript"));
            if (!iframeDocumentState.has(this)) identity(this, detachedDocuments);
            return null;
        }
    }

    const iframeDocuments = new Map();
    const iframeDocumentState = new WeakMap();
    const iframeNodeState = new WeakMap();

    function wrapIframeDocument(generation) {
        if (generation === null) return null;
        let doc = iframeDocuments.get(generation);
        if (doc === undefined) {
            doc = create(EmbeddedFrameDocument.prototype);
            iframeDocumentState.set(doc, { generation, nodes: new Map(), listeners: [] });
            iframeDocuments.set(generation, doc);
        }
        return doc;
    }

    function wrapIframeNode(doc, id, knownKind) {
        if (id === null) return null;
        const state = identity(doc, iframeDocumentState);
        let wrapper = state.nodes.get(id);
        if (wrapper !== undefined) return wrapper;
        const kind = knownKind ?? native("iframeNode", state.generation, "type", id);
        if (kind === 9) return doc;
        if (kind === 0 || kind === null) return null;
        const prototype = kind === 1 ? EmbeddedFrameElement.prototype :
            kind === 3 ? EmbeddedFrameText.prototype : Node.prototype;
        wrapper = create(prototype);
        iframeNodeState.set(wrapper, { document: doc, generation: state.generation, id });
        if (kind !== 1 && kind !== 3) {
            copyMembers(wrapper, iframeNodeMembers, Object.getOwnPropertyNames(iframeNodeMembers));
        }
        state.nodes.set(id, wrapper);
        return wrapper;
    }

    function changeElementPointerCapture(receiver, operation, pointerId) {
        if (!(receiver instanceof Element)) throw new TypeError("Illegal invocation");
        const frame = iframeNodeState.get(receiver);
        const id = pointerId | 0;
        let result;
        if (frame !== undefined) {
            const endpoint = native("iframeListenerEndpoint", frame.generation);
            result = typeof endpoint === "function"
                ? apply(endpoint, undefined, ["iframe-pointer-capture", [frame.id, operation, id]])
                : operation === "has" ? false : "NotFoundError";
        } else {
            result = native("elementPointerCapture", identity(receiver, nodeIds), operation, id);
        }
        if (result === "TypeError") throw new TypeError("Illegal invocation");
        if (typeof result === "string") throw new DOMException("Could not change pointer capture", result);
        return result === true;
    }

    const pendingIframeListeners = new Set();
    const iframeEvents = new WeakMap();

    function iframeEventView(doc, event, targets) {
        let entry = iframeEvents.get(event);
        if (entry === undefined) {
            const aliases = new Map();
            const methods = new Map();
            const view = new Proxy(event, {
                get(actual, name) {
                    const value = get(actual, name, actual);
                    if (name === "target" || name === "currentTarget" || name === "relatedTarget" || name === "srcElement") {
                        return aliases.get(value) ?? value;
                    }
                    if (typeof value !== "function" || name === "constructor") return value;
                    const saved = methods.get(name);
                    if (saved?.value === value) return saved.method;
                    const method = name === "composedPath"
                        ? () => apply(value, actual, []).map(node => aliases.get(node) ?? node)
                        : (...args) => apply(value, actual, args);
                    methods.set(name, { value, method });
                    return method;
                },
                set(actual, name, value) { return Reflect.set(actual, name, value, actual); }
            });
            entry = { aliases, view };
            iframeEvents.set(event, entry);
        }
        for (const [target, id, kind] of targets) {
            if (!entry.aliases.has(target)) {
                const alias = id === 4294967295 ? doc.defaultView : wrapIframeNode(doc, id, kind);
                entry.aliases.set(target, alias);
            }
        }
        return entry.view;
    }

    function attachIframeListener(doc, state, entry, endpoint) {
        const forward = (event, targets) => {
            if (entry.options.once) {
                const index = state.listeners.indexOf(entry);
                if (index !== -1) state.listeners.splice(index, 1);
            }
            return invokeListener(entry.callback, entry.target, iframeEventView(doc, event, targets));
        };
        entry.childCallback = apply(endpoint, undefined, ["iframe-listener-add",
            [entry.id, entry.type, forward, entry.options]]);
    }

    function changeIframeListener(target, type, callback, options, adding) {
        const node = iframeNodeState.get(target);
        const doc = node?.document ?? target;
        const state = iframeDocumentState.get(doc);
        if (state === undefined) return false;
        type = domString(type);
        if (adding && callback == null) return true;
        const capture = listenerCapture(options);
        const index = state.listeners.findIndex(entry => entry.target === target &&
            entry.type === type && entry.callback === callback && entry.options.capture === capture);
        const endpoint = native("iframeListenerEndpoint", state.generation);
        if (adding && index === -1 && endpoint !== undefined) {
            const entry = {
                id: node?.id ?? 4294967294, target, type, callback,
                options: {capture, once: Boolean(options && options.once), passive: Boolean(options && options.passive)},
                childCallback: null,
            };
            state.listeners.push(entry);
            if (endpoint === null) pendingIframeListeners.add(doc);
            else attachIframeListener(doc, state, entry, endpoint);
        } else if (!adding && index !== -1) {
            const [entry] = state.listeners.splice(index, 1);
            if (typeof endpoint === "function" && entry.childCallback !== null) {
                apply(endpoint, undefined, ["iframe-listener-remove",
                    [entry.id, entry.type, entry.childCallback, capture]]);
            }
        }
        return true;
    }

    function installPendingIframeListeners() {
        for (const doc of pendingIframeListeners) {
            const state = identity(doc, iframeDocumentState);
            const endpoint = native("iframeListenerEndpoint", state.generation);
            if (endpoint === null) continue;
            pendingIframeListeners.delete(doc);
            if (typeof endpoint !== "function") continue;
            for (const entry of state.listeners) {
                if (entry.childCallback === null) attachIframeListener(doc, state, entry, endpoint);
            }
        }
    }

    function querySelectorResult(operation, ...args) {
        const result = native(operation, ...args);
        if (result === "SyntaxError") throw new DOMException("Invalid selector", "SyntaxError");
        return result;
    }

    function iframeNode(receiver, action, ...args) {
        const {generation, id} = identity(receiver, iframeNodeState);
        return native("iframeNode", generation, action, id, ...args);
    }

    function elementScrollMetric(element, name) {
        return iframeNodeState.has(element) ? iframeNode(element, name) ?? 0 : native(name, identity(element, nodeIds));
    }

    class EmbeddedFrameDocument extends Document {
        get activeViewTransition() {
            const {generation} = identity(this, iframeDocumentState);
            return viewTransitions.get(native("iframeViewTransitionActive", generation)) ?? null;
        }
        startViewTransition(options) {
            identity(this, iframeDocumentState);
            return startViewTransition(null, options, this);
        }
        get nodeName() { identity(this, iframeDocumentState); return "#document"; }
        get nodeType() { identity(this, iframeDocumentState); return 9; }
        get ownerDocument() { identity(this, iframeDocumentState); return null; }
        get parentNode() { identity(this, iframeDocumentState); return null; }
        get documentElement() {
            const {generation} = identity(this, iframeDocumentState);
            return wrapIframeNode(this, native("iframeDocumentElement", generation));
        }
        get body() {
            const {generation} = identity(this, iframeDocumentState);
            return wrapIframeNode(this, native("iframeNode", generation, "body"));
        }
        get activeElement() {
            const {generation} = identity(this, iframeDocumentState);
            return wrapIframeNode(this, native("iframeNode", generation, "activeElement")) ?? this.body ?? this.documentElement;
        }
        get scrollingElement() {
            const {generation} = identity(this, iframeDocumentState);
            return wrapIframeNode(this, native("iframeNode", generation, "scrollingElement"));
        }
        getElementById(id) {
            const {generation} = identity(this, iframeDocumentState);
            if (arguments.length === 0) throw new TypeError("Expected an ID");
            return wrapIframeNode(this, native("iframeNode", generation, "getElementById", domString(id)));
        }
        querySelector(selector) {
            const {generation} = identity(this, iframeDocumentState);
            if (arguments.length === 0) throw new TypeError("Expected a selector");
            return wrapIframeNode(this, querySelectorResult("iframeNode", generation, "querySelector", domString(selector)));
        }
        createTextNode(value) {
            const {generation} = identity(this, iframeDocumentState);
            if (arguments.length === 0) throw new TypeError("Expected text data");
            return wrapIframeNode(this, native("iframeNode", generation, "createText", domString(value)));
        }
    }

    const iframeNodeMembers = {
        get nodeType() { return nodeIds.has(this) ? get(nodePrototype, "nodeType", this) : iframeNode(this, "type"); },
        get nodeName() { return nodeIds.has(this) ? get(nodePrototype, "nodeName", this) : iframeNode(this, "name"); },
        get isConnected() { return nodeIds.has(this) ? get(nodePrototype, "isConnected", this) : iframeNode(this, "connected"); },
        get ownerDocument() {
            return nodeIds.has(this) ? get(nodePrototype, "ownerDocument", this) : identity(this, iframeNodeState).document;
        },
        get parentNode() {
            return nodeIds.has(this) ? get(nodePrototype, "parentNode", this) :
                wrapIframeNode(this.ownerDocument, iframeNode(this, "parent"));
        },
        get childNodes() {
            return nodeIds.has(this) ? get(nodePrototype, "childNodes", this) :
                iframeNode(this, "children").map(id => wrapIframeNode(this.ownerDocument, id));
        },
    };

    class EmbeddedFrameElement extends HTMLElement {
        get textContent() {
            return nodeIds.has(this) ? super.textContent : iframeNode(this, "textContent");
        }
        set textContent(value) {
            if (nodeIds.has(this)) super.textContent = value;
            else iframeNode(this, "setTextContent", value === null ? "" : domString(value));
        }
        getAttribute(name) {
            if (nodeIds.has(this)) return apply(nodePrototype.getAttribute, this, [name]);
            return iframeNode(this, "getAttribute", domString(name));
        }
        setAttribute(name, value) {
            if (nodeIds.has(this)) return apply(nodePrototype.setAttribute, this, [name, value]);
            iframeNode(this, "setAttribute", domString(name), domString(value));
        }
        matches(selectors) {
            if (nodeIds.has(this)) return apply(nodePrototype.matches, this, [selectors]);
            return iframeNode(this, "matches", domString(selectors));
        }
        get innerHTML() {
            return nodeIds.has(this) ? super.innerHTML : iframeNode(this, "innerHTML");
        }
        set innerHTML(value) {
            if (nodeIds.has(this)) super.innerHTML = value;
            else iframeNode(this, "setInnerHTML", value == null ? "" : domString(value));
        }
        get innerText() {
            return nodeIds.has(this) ? super.innerText : iframeNode(this, "innerText");
        }
        set innerText(value) {
            if (nodeIds.has(this)) super.innerText = value;
            else iframeNode(this, "setInnerText", value === null ? "" : domString(value));
        }
        get localName() {
            return nodeIds.has(this) ? get(nodePrototype, "localName", this) : iframeNode(this, "localName");
        }
        get namespaceURI() {
            return nodeIds.has(this) ? get(nodePrototype, "namespaceURI", this) : iframeNode(this, "namespace");
        }
        appendChild(child) {
            if (nodeIds.has(this)) return apply(nodePrototype.appendChild, this, [child]);
            const parent = identity(this, iframeNodeState);
            const text = identity(child, iframeNodeState);
            if (text.generation !== parent.generation || child.nodeType !== 3) {
                throw new DOMException("Expected text in this document", "NotSupportedError");
            }
            iframeNode(this, "appendText", text.id);
            return child;
        }
        get style() {
            let value = styles.get(this);
            if (value === undefined) {
                const id = iframeNodeState.get(this)?.id ?? identity(this, nodeIds);
                value = styleDeclaration(id, false, undefined, (action, ...args) => {
                    const state = iframeNodeState.get(this);
                    const currentId = state?.id ?? identity(this, nodeIds);
                    return native("iframeRootStyle", state?.generation ?? null, currentId, action, ...args);
                });
                styles.set(this, value);
            }
            return value;
        }
        set style(value) { this.style.cssText = value; }
    }

    class EmbeddedFrameText extends Text {
        get data() { return nodeIds.has(this) ? super.data : iframeNode(this, "text"); }
        set data(value) {
            if (nodeIds.has(this)) super.data = value;
            else iframeNode(this, "setText", domString(value));
        }
        appendData(value) {
            if (arguments.length === 0) throw new TypeError("Expected character data");
            if (nodeIds.has(this)) super.appendData(value);
            else iframeNode(this, "appendData", domString(value));
        }
    }

    for (const prototype of [EmbeddedFrameElement.prototype, EmbeddedFrameText.prototype]) {
        copyMembers(prototype, iframeNodeMembers, Object.getOwnPropertyNames(iframeNodeMembers));
    }

    function adoptIframeNode(child, parentId, referenceId) {
        const state = identity(child, iframeNodeState);
        const {document: source, generation, id} = state;
        const adopted = native("iframeAdoptNode", generation, id, parentId, referenceId);
        if (typeof adopted === "string") throw new DOMException("Cannot adopt this child node", adopted);
        if (adopted === null) throw new TypeError("Expected a child Text or Element node");
        const children = identity(source, iframeDocumentState).nodes;
        const rebind = (from, to) => {
            const wrapper = children.get(from);
            if (wrapper !== undefined) {
                children.delete(from);
                iframeNodeState.delete(wrapper);
                nodeIds.set(wrapper, to);
                nodes.set(to, wrapper);
            }
        };
        if (typeof adopted === "number") {
            rebind(id, adopted);
            return adopted;
        }
        for (const [from, to] of adopted) rebind(from, to);
        return adopted[0][1];
    }

    const nodeConstants = {
        ELEMENT_NODE: 1, ATTRIBUTE_NODE: 2, TEXT_NODE: 3, CDATA_SECTION_NODE: 4,
        ENTITY_REFERENCE_NODE: 5, ENTITY_NODE: 6, PROCESSING_INSTRUCTION_NODE: 7,
        COMMENT_NODE: 8, DOCUMENT_NODE: 9, DOCUMENT_TYPE_NODE: 10, DOCUMENT_FRAGMENT_NODE: 11,
        NOTATION_NODE: 12, DOCUMENT_POSITION_DISCONNECTED: 1, DOCUMENT_POSITION_PRECEDING: 2,
        DOCUMENT_POSITION_FOLLOWING: 4, DOCUMENT_POSITION_CONTAINS: 8,
        DOCUMENT_POSITION_CONTAINED_BY: 16, DOCUMENT_POSITION_IMPLEMENTATION_SPECIFIC: 32
    };
    for (const [name, value] of Object.entries(nodeConstants)) {
        Object.defineProperty(Node, name, {value, enumerable: true});
        Object.defineProperty(Node.prototype, name, {value, enumerable: true});
    }

    const svgUseInstances = new WeakMap();
    const nodeLists = new WeakMap();

    class NodeList {
        constructor() { throw new TypeError("Illegal constructor"); }
        get length() { return identity(this, nodeLists).length; }
        item(index) {
            if (arguments.length === 0) throw new TypeError("Expected a node index");
            return identity(this, nodeLists)[number(index) >>> 0] ?? null;
        }
        entries() { return identity(this, nodeLists).entries(); }
        keys() { return identity(this, nodeLists).keys(); }
        values() { return identity(this, nodeLists).values(); }
        [Symbol.iterator]() { return this.values(); }
        forEach(callback, receiver) {
            if (typeof callback !== "function") throw new TypeError("Expected a callback");
            identity(this, nodeLists).forEach((node, index) => apply(callback, receiver, [node, index, this]));
        }
    }
    Object.defineProperty(NodeList.prototype, Symbol.toStringTag, {value: "NodeList", configurable: true});

    function wrapNodeList(ids) {
        const list = create(NodeList.prototype);
        const nodes = ids.map(wrapNode);
        nodeLists.set(list, nodes);
        nodes.forEach((node, index) => Object.defineProperty(list, index, {value: node, enumerable: true}));
        return list;
    }

    const htmlCollections = new WeakMap();

    function collectionElements(collection) {
        return identity(collection, htmlCollections)().map(wrapNode);
    }

    function collectionNames(element) {
        return element.namespaceURI === "http://www.w3.org/1999/xhtml"
            ? [element.id, element.getAttribute("name")] : [element.id];
    }

    function namedCollectionElement(elements, name) {
        if (name === "") return null;
        return elements.find(element => collectionNames(element).includes(name)) ?? null;
    }

    class HTMLCollection {
        constructor() { throw new TypeError("Illegal constructor"); }
        get length() { return collectionElements(this).length; }
        item(index) {
            if (arguments.length === 0) throw new TypeError("Expected an element index");
            return collectionElements(this)[number(index) >>> 0] ?? null;
        }
        namedItem(name) {
            if (arguments.length === 0) throw new TypeError("Expected an element name");
            return namedCollectionElement(collectionElements(this), domString(name));
        }
        [Symbol.iterator]() { return Array.prototype.values.call(this); }
    }
    Object.defineProperty(HTMLCollection.prototype, Symbol.toStringTag,
        {value: "HTMLCollection", configurable: true});

    function collectionProperty(target, key, elements) {
        const index = ruleIndex(key);
        if (index !== null && index < elements.length) return {value: elements[index], enumerable: true, configurable: true};
        if (typeof key !== "string" || has(target, key)) return undefined;
        const element = namedCollectionElement(elements, key);
        if (element !== null) return {value: element, enumerable: false, configurable: true};
    }

    function wrapHTMLCollection(resolve) {
        const elements = () => collectionElements(wrapper);
        const wrapper = new Proxy(create(HTMLCollection.prototype), {
            get(target, key, receiver) {
                if (typeof key !== "string" || has(target, key)) return get(target, key, receiver);
                return collectionProperty(target, key, elements())?.value;
            },
            has(target, key) {
                return has(target, key) || typeof key === "string" && collectionProperty(target, key, elements()) !== undefined;
            },
            getOwnPropertyDescriptor(target, key) {
                return Object.getOwnPropertyDescriptor(target, key) ?? collectionProperty(target, key, elements());
            },
            ownKeys(target) {
                const items = elements();
                const keys = new Set(items.map((_, index) => string(index)));
                for (const element of items) {
                    for (const name of collectionNames(element)) {
                        if (name && !has(target, name)) keys.add(name);
                    }
                }
                for (const key of Reflect.ownKeys(target)) keys.add(key);
                return [...keys];
            }
        });
        htmlCollections.set(wrapper, resolve);
        return wrapper;
    }

    const computedStyleMaps = new WeakMap();
    const styleMapElements = new WeakMap();
    const typedStyleValues = new WeakMap();

    class CSSStyleValue {
        constructor() { throw new TypeError("Illegal constructor"); }
        toString() { return identity(this, typedStyleValues).text; }
    }
    class CSSImageValue extends CSSStyleValue {}

    class CSSKeywordValue extends CSSStyleValue {
        get value() { return identity(this, typedStyleValues).text; }
    }

    class CSSUnitValue extends CSSStyleValue {
        get value() { return identity(this, typedStyleValues).value; }
        get unit() { return identity(this, typedStyleValues).unit; }
    }

    function reifyComputedValue([text, image, url]) {
        const numeric = !image && /^(-?(?:\d+(?:\.\d*)?|\.\d+)(?:e[+-]?\d+)?)([a-z]+|%)?$/i.exec(text);
        const keyword = !image && !numeric && /^-?[a-z][\w-]*$/i.test(text);
        const value = create(image ? CSSImageValue.prototype : numeric ? CSSUnitValue.prototype :
            keyword ? CSSKeywordValue.prototype : CSSStyleValue.prototype);
        const unit = numeric?.[2] === "%" ? "percent" : numeric?.[2] ?? "number";
        typedStyleValues.set(value, {text, image, url, value: numeric ? number(numeric[1]) : undefined, unit});
        return value;
    }

    class StylePropertyMapReadOnly {
        constructor() { throw new TypeError("Illegal constructor"); }
        get(property) { return this.getAll(property)[0]; }
        getAll(property) {
            const values = native("computedStyleMapValues", identity(this, styleMapElements), domString(property));
            if (values === null) throw new TypeError("Unknown CSS property");
            return values.map(reifyComputedValue);
        }
        has(property) { return this.getAll(property).length !== 0; }
    }

    function requireWritableSvgUseNode(node) {
        if (svgUseInstances.has(node)) throw new DOMException("SVG instance is read-only", "NoModificationAllowedError");
    }

    const nodePrototype = {
        get correspondingElement() { return svgUseInstances.get(this)?.source ?? null; },
        get correspondingUseElement() { return svgUseInstances.get(this)?.host ?? null; },
        computedStyleMap() {
            const id = identity(this, nodeIds);
            let map = computedStyleMaps.get(this);
            if (map === undefined) {
                map = create(StylePropertyMapReadOnly.prototype);
                styleMapElements.set(map, id);
                computedStyleMaps.set(this, map);
            }
            return map;
        },
        __proto__: Node.prototype,
        get innerHTML() { return native("innerHTML", identity(this, nodeIds)); },
        set innerHTML(value) {
            requireWritableSvgUseNode(this);
            native("setInnerHTML", identity(this, nodeIds), value == null ? "" : domString(value));
        },
        get outerHTML() { return native("outerHTML", identity(this, nodeIds)); },
        insertAdjacentHTML(position, markup) {
            if (arguments.length < 2) throw new TypeError("Expected position and markup");
            requireWritableSvgUseNode(this);
            const error = native("insertAdjacentHTML", identity(this, nodeIds), domString(position), domString(markup));
            if (error !== null) throw new DOMException("Cannot insert adjacent HTML", error);
        },
        get isConnected() { return native("connected", identity(this, nodeIds)); },
        get activeViewTransition() {
            const id = identity(this, nodeIds);
            if (native("nodeType", id) !== 1) throw new TypeError("Illegal invocation");
            return activeViewTransition(id);
        },
        startViewTransition(options) {
            const id = identity(this, nodeIds);
            if (native("nodeType", id) !== 1) throw new TypeError("Illegal invocation");
            return startViewTransition(id, options);
        },
        matches(selectors) { return native("matches", identity(this, nodeIds), domString(selectors)); },
        closest(selectors) { return wrapNode(native("closest", identity(this, nodeIds), domString(selectors))); },
        focus() { native("focus", identity(this, nodeIds)); },
        blur() { native("blur", identity(this, nodeIds)); },
        get offsetLeft() { return native("offsetLeft", identity(this, nodeIds)); },
        get offsetTop() { return native("offsetTop", identity(this, nodeIds)); },
        get offsetParent() { return wrapNode(native("offsetParent", identity(this, nodeIds))); },
        get clientWidth() { return elementScrollMetric(this, "clientWidth"); },
        get clientHeight() { return elementScrollMetric(this, "clientHeight"); },
        get clientLeft() { return elementScrollMetric(this, "clientLeft"); },
        get clientTop() { return elementScrollMetric(this, "clientTop"); },
        get scrollLeft() { return elementScrollMetric(this, "scrollLeft"); },
        set scrollLeft(value) {
            if (iframeNodeState.has(this)) iframeNode(this, "setScrollLeft", scrollCoordinate(value));
            else native("scrollTo", identity(this, nodeIds), scrollCoordinate(value), null, "auto");
        },
        get scrollTop() { return elementScrollMetric(this, "scrollTop"); },
        set scrollTop(value) {
            if (iframeNodeState.has(this)) iframeNode(this, "setScrollTop", scrollCoordinate(value));
            else native("scrollTo", identity(this, nodeIds), null, scrollCoordinate(value), "auto");
        },
        get scrollWidth() { return elementScrollMetric(this, "scrollWidth"); },
        get scrollHeight() { return elementScrollMetric(this, "scrollHeight"); },
        scroll(...args) { scroll("scrollTo", identity(this, nodeIds), args); },
        scrollTo(...args) { scroll("scrollTo", identity(this, nodeIds), args); },
        scrollBy(...args) { scroll("scrollBy", identity(this, nodeIds), args); },
        scrollIntoView(options = true) {
            const block = typeof options === "boolean" ? (options ? "start" : "end") :
                domString(options?.block ?? "start");
            const inline = domString(options?.inline ?? "nearest");
            const behavior = domString(options?.behavior ?? "auto");
            if (block !== "start" && block !== "nearest" || inline !== "nearest" ||
                behavior !== "auto" || options?.container === "nearest") {
                throw new DOMException("This scrollIntoView alignment is unavailable", "NotSupportedError");
            }
            native("scrollIntoView", identity(this, nodeIds), block === "nearest");
        },
        cloneNode(deep = false) { return wrapNode(native("cloneNode", identity(this, nodeIds), Boolean(deep))); },
        get nodeType() { return native("nodeType", identity(this, nodeIds)); },
        get nodeName() { return native("nodeName", identity(this, nodeIds)); },
        get tagName() { return this.nodeType === 1 ? this.nodeName : undefined; },
        get localName() { return this.nodeType === 1 ? native("localName", identity(this, nodeIds)) : null; },
        get namespaceURI() { return native("namespaceURI", identity(this, nodeIds)); },
        get id() { return this.getAttribute("id") ?? ""; },
        set id(value) { this.setAttribute("id", value); },
        get parentNode() {
            const parent = wrapNode(native("parentNode", identity(this, nodeIds)));
            const owner = detachedOwners.get(this);
            return parent ?? (owner?.documentElement === this ? owner : null);
        },
        get parentElement() { const parent = this.parentNode; return parent?.nodeType === 1 ? parent : null; },
        get previousSibling() { return siblingNode(this, false); },
        get nextSibling() { return siblingNode(this, true); },
        get childNodes() { return native("childNodes", identity(this, nodeIds)).map(wrapNode); },
        get children() { return this.childNodes.filter(child => child.nodeType === 1); },
        get firstChild() { return this.childNodes[0] ?? null; },
        get firstElementChild() { return this.children[0] ?? null; },
        get lastChild() { return this.childNodes.at(-1) ?? null; },
        get lastElementChild() { return this.children.at(-1) ?? null; },
        get ownerDocument() {
            let node = this;
            while (node !== null && node !== document) {
                const owner = detachedOwners.get(node);
                if (owner !== undefined) return owner;
                node = wrapNode(native("parentNode", identity(node, nodeIds)));
            }
            return document;
        },
        get sheet() {
            const owner = identity(this, nodeIds);
            const slot = native("elementSheet", owner);
            if (slot !== null) return pageSheet(slot);
            return native("shadowElementSheet", owner) ? shadowSheet(owner) : null;
        },
        querySelector(selector) { return wrapNode(querySelectorResult("querySelectorWithin", identity(this, nodeIds), domString(selector))); },
        querySelectorAll(selector) { return querySelectorResult("querySelectorAllWithin", identity(this, nodeIds), domString(selector)).map(wrapNode); },
        getElementsByTagName(name) {
            if (arguments.length === 0 || this.nodeType !== 1) throw new TypeError("Illegal invocation");
            const root = identity(this, nodeIds);
            const tag = domString(name);
            const htmlNames = detachedDocuments.get(this.ownerDocument)?.mime;
            return wrapHTMLCollection(() => native("getElementsByTagName", root, tag, false,
                htmlNames === undefined ? undefined : htmlNames === "text/html"));
        },
        getElementsByClassName(names) {
            if (arguments.length === 0 || this.nodeType !== 1) throw new TypeError("Illegal invocation");
            const root = identity(this, nodeIds);
            const classes = domString(names);
            const quirks = detachedDocuments.has(this.ownerDocument) ? false : undefined;
            return wrapHTMLCollection(() => native("getElementsByClassName", root, classes, false, quirks));
        },
        remove() {
            requireWritableSvgUseNode(this);
            const id = identity(this, nodeIds);
            const owner = detachedOwners.get(this);
            if (owner?.documentElement === this) detachedDocuments.get(owner).root = null;
            native("removeNode", id);
        },
        removeChild(child) {
            requireWritableSvgUseNode(this);
            if (child.parentNode !== this) throw new DOMException("The node is not a child", "NotFoundError");
            child.remove();
            return child;
        },
        insertBefore(child, reference) {
            requireWritableSvgUseNode(this);
            requireWritableSvgUseNode(child);
            const parentId = identity(this, nodeIds);
            const referenceId = reference == null ? null : identity(reference, nodeIds);
            const childId = nodeIds.get(child) ?? adoptIframeNode(child, parentId, referenceId);
            requireValidNodeInsertion(parentId, childId, referenceId);
            adoptInto(this.ownerDocument, child);
            native("insertBefore", parentId, childId, referenceId);
            return child;
        },
        append(...children) {
            for (const child of children) {
                this.appendChild(nodeIds.has(child) || iframeNodeState.has(child) ? child : document.createTextNode(child));
            }
        },
        replaceChildren(...children) {
            requireWritableSvgUseNode(this);
            const nodes = children.map(child => nodeIds.has(child) || iframeNodeState.has(child) ?
                child : document.createTextNode(child));
            for (const child of this.childNodes) child.remove();
            this.append(...nodes);
        },
        getBoundingClientRect() {
            const rect = iframeNodeState.has(this)
                ? iframeNode(this, "bounds")
                : native("bounds", identity(this, nodeIds));
            return new DOMRect(...(rect ?? []));
        },
        getClientRects() {
            const rects = iframeNodeState.has(this)
                ? iframeNode(this, "clientRects")
                : native("clientRects", identity(this, nodeIds));
            return wrapRectList(rects ?? []);
        },
        play() {
            return native("mediaPlay", identity(this, nodeIds)) ? Promise.resolve() :
                Promise.reject(new DOMException("Playback is unavailable", "NotSupportedError"));
        },
        pause() { native("mediaPause", identity(this, nodeIds)); },
        getTotalLength() {
            const length = native("svgTotalLength", identity(this, nodeIds));
            if (length === null) throw new DOMException("Geometry is unavailable", "InvalidStateError");
            return length;
        },
        get currentTranslate() {
            const id = identity(this, nodeIds);
            if (!svgOffsets.has(this)) {
                const coordinates = {};
                for (const [index, key] of ["x", "y"].entries()) {
                    Object.defineProperty(coordinates, key, {
                        get() { return native("svgCurrentTranslate", id)[index]; },
                        set(value) {
                            const position = native("svgCurrentTranslate", id);
                            position[index] = number(value);
                            native("setSvgCurrentTranslate", id, ...position);
                        },
                        enumerable: true
                    });
                }
                svgOffsets.set(this, coordinates);
            }
            return svgOffsets.get(this);
        },
        get viewBox() {
            const node = this;
            if (!svgBoxes.has(node)) {
                const baseVal = {};
                const animVal = {};
                function parts() {
                    const values = (node.getAttribute("viewBox") ?? "").trim().split(/[\s,]+/).map(number);
                    return values.length === 4 && values.every(Number.isFinite) ? values : [0, 0, 0, 0];
                }
                for (const [index, key] of ["x", "y", "width", "height"].entries()) {
                    Object.defineProperty(baseVal, key, {
                        get() { return parts()[index]; },
                        set(value) {
                            const values = parts();
                            values[index] = number(value);
                            if (!Number.isFinite(values[index])) throw new TypeError("Expected a finite viewBox component");
                            node.setAttribute("viewBox", values.join(" "));
                        }
                    });
                    Object.defineProperty(animVal, key, {
                        get() { return parts()[index]; },
                        set() { throw new DOMException("Read only", "NoModificationAllowedError"); }
                    });
                }
                svgBoxes.set(node, { baseVal, animVal });
            }
            return svgBoxes.get(node);
        },
        get currentScale() { return native("svgCurrentScale", identity(this, nodeIds)); },
        set currentScale(value) { native("setSvgCurrentScale", identity(this, nodeIds), number(value)); },
        getBBox(options = null) {
            const id = identity(this, nodeIds);
            if (options != null && typeof options !== "object" && typeof options !== "function") {
                throw new TypeError("Expected SVG bounding box options");
            }
            const fill = options == null ? undefined : options.fill;
            const stroke = options == null ? undefined : options.stroke;
            const box = native("svgBBox", id, fill === undefined || !!fill, !!stroke);
            if (box === null) throw new TypeError("Expected an SVG element");
            return new DOMRect(...box);
        },
        getIntersectionList(rect, reference = null) {
            if (rect === null || typeof rect !== "object") throw new TypeError("Expected an SVG rectangle");
            const ids = native("svgIntersectionList", identity(this, nodeIds), number(rect.x), number(rect.y),
                number(rect.width), number(rect.height), reference === null ? null : identity(reference, nodeIds));
            if (ids === null) throw new TypeError("Expected an SVG viewport");
            return wrapNodeList(ids);
        },
        pauseAnimations() { native("svgPause", identity(this, nodeIds), true); },
        unpauseAnimations() { native("svgPause", identity(this, nodeIds), false); },
        animationsPaused() { return native("svgAnimationsPaused", identity(this, nodeIds)); },
        getCurrentTime() { return native("svgTime", identity(this, nodeIds)); },
        setCurrentTime(time) { native("svgSetTime", identity(this, nodeIds), number(time)); },
        animate(keyframes, options) {
            const target = identity(this, nodeIds);
            const timing = effectTiming(options);
            const frames = effectFrames(keyframes);
            const id = native("animationCreate", target, stringifyJson(frames), stringifyJson(timing));
            if (id === "TypeError") throw new TypeError("Invalid keyframe effect");
            if (typeof id === "string") throw new DOMException("Cannot create the animation", id);
            return wrapAnimation(id);
        },
        getAnimations(options) { return animationsFor(identity(this, nodeIds), options); },
        beginElement() { this.beginElementAt(0); },
        beginElementAt(offset) { native("svgBegin", identity(this, nodeIds), number(offset)); },
        endElement() { this.endElementAt(0); },
        endElementAt(offset) { native("svgEnd", identity(this, nodeIds), number(offset)); },
        addEventListener(type, callback, options) { addListener(this, type, callback, options); },
        removeEventListener(type, callback, options) { removeListener(this, type, callback, options); },
        getAttributeNS(namespace, name) {
            return native("getAttributeNS", identity(this, nodeIds), namespace == null ? "" : domString(namespace), domString(name));
        },
        hasAttributeNS(namespace, name) { return this.getAttributeNS(namespace, name) !== null; },
        setAttributeNS(namespace, name, value) {
            requireWritableSvgUseNode(this);
            namespace = namespace == null ? "" : domString(namespace);
            name = domString(name);
            native("setAttributeNS", identity(this, nodeIds), namespace, name, domString(value));
            if (namespace === "") syncSvgTransformAttribute(this, name);
        },
        removeAttributeNS(namespace, name) {
            requireWritableSvgUseNode(this);
            namespace = namespace == null ? "" : domString(namespace);
            name = domString(name);
            native("removeAttributeNS", identity(this, nodeIds), namespace, name);
            if (namespace === "") syncSvgTransformAttribute(this, name);
        },
        get className() { return this.getAttribute("class") ?? ""; },
        set className(value) { this.setAttribute("class", value); },
        get title() { return this.getAttribute("title") ?? ""; },
        set title(value) { this.setAttribute("title", value); },
        get offsetWidth() { return native("offsetWidth", identity(this, nodeIds)); },
        get offsetHeight() { return native("offsetHeight", identity(this, nodeIds)); },
        get style() {
            const id = identity(this, nodeIds);
            let value = styles.get(this);
            if (value === undefined) {
                value = styleDeclaration(id, false);
                styles.set(this, value);
            }
            return value;
        },
        set style(value) {
            this.style.cssText = value;
        },
        get textContent() {
            return native("getTextContent", identity(this, nodeIds));
        },
        set textContent(value) {
            requireWritableSvgUseNode(this);
            native("setTextContent", identity(this, nodeIds), value === null ? "" : domString(value));
        },
        get classList() {
            if (!iframeNodeState.has(this)) identity(this, nodeIds);
            let value = classLists.get(this);
            if (value === undefined) {
                value = create(tokenListPrototype);
                tokenLists.set(value, this);
                classLists.set(this, value);
            }
            return value;
        },
        set classList(value) { this.setAttribute("class", value); },
        appendChild(child) {
            requireWritableSvgUseNode(this);
            requireWritableSvgUseNode(child);
            const parentId = identity(this, nodeIds);
            const childId = nodeIds.get(child) ?? adoptIframeNode(child, parentId, null);
            requireValidNodeInsertion(parentId, childId, null);
            adoptInto(this.ownerDocument, child);
            native("appendChild", parentId, childId);
            return child;
        },
        getAttributeNames() {
            return native("getAttributeNames", identity(this, nodeIds));
        },
        getAttribute(name) {
            return native("getAttribute", identity(this, nodeIds), domString(name));
        },
        setAttribute(name, value) {
            requireWritableSvgUseNode(this);
            name = domString(name);
            native("setAttribute", identity(this, nodeIds), name, domString(value));
            syncSvgTransformAttribute(this, name);
        },
        removeAttribute(name) {
            requireWritableSvgUseNode(this);
            name = domString(name);
            native("removeAttribute", identity(this, nodeIds), name);
            syncSvgTransformAttribute(this, name);
        },
        hasAttribute(name) {
            return native("getAttribute", identity(this, nodeIds), domString(name)) !== null;
        }
    };

    class DOMStringMap {
        constructor() { throw new TypeError("Illegal constructor"); }
    }
    Object.defineProperty(DOMStringMap.prototype, Symbol.toStringTag, {value: "DOMStringMap", configurable: true});

    function datasetAttributeName(key) {
        return "data-" + key.replace(/[A-Z]/g, letter => "-" + letter.toLowerCase());
    }

    function elementDataset(element) {
        const id = identity(element, nodeIds);
        let dataset = datasets.get(element);
        if (dataset !== undefined) return dataset;

        const target = create(DOMStringMap.prototype);
        const read = key => typeof key === "string" && !/-[a-z]/.test(key)
            ? native("getAttribute", id, datasetAttributeName(key)) : null;
        const write = (key, value) => {
            const text = domString(value);
            if (/-[a-z]/.test(key)) throw new DOMException("Invalid dataset property name", "SyntaxError");
            if (/[\0\t\n\f\r /=\>]/.test(key)) {
                throw new DOMException("Invalid dataset attribute name", "InvalidCharacterError");
            }
            requireWritableSvgUseNode(element);
            native("setAttribute", id, datasetAttributeName(key), text);
            return true;
        };
        dataset = new Proxy(target, {
            get(_, key, receiver) { return read(key) ?? Reflect.get(target, key, receiver); },
            has(_, key) { return read(key) !== null || Reflect.has(target, key); },
            set(_, key, value, receiver) {
                return typeof key === "string" && receiver === dataset ? write(key, value) :
                    Reflect.set(target, key, value, receiver);
            },
            ownKeys() {
                const names = native("getAttributeNames", id)
                    .filter(name => name.startsWith("data-") && !/[A-Z]/.test(name.slice(5)))
                    .map(name => name.slice(5).replace(/-[a-z]/g, pair => pair[1].toUpperCase()));
                return [...names, ...Reflect.ownKeys(target)];
            },
            getOwnPropertyDescriptor(_, key) {
                const value = read(key);
                return value === null ? Reflect.getOwnPropertyDescriptor(target, key) :
                    {value, writable: true, enumerable: true, configurable: true};
            },
            defineProperty(_, key, descriptor) {
                if (typeof key !== "string") return Reflect.defineProperty(target, key, descriptor);
                if ("get" in descriptor || "set" in descriptor || descriptor.configurable === false) return false;
                return write(key, descriptor.value);
            },
            deleteProperty(_, key) {
                if (read(key) === null) return Reflect.deleteProperty(target, key);
                requireWritableSvgUseNode(element);
                native("removeAttribute", id, datasetAttributeName(key));
                return true;
            },
            preventExtensions() { return false; },
        });
        datasets.set(element, dataset);
        return dataset;
    }

    for (const iface of [HTMLElement, SVGElement, MathMLElement]) {
        Object.defineProperty(iface.prototype, "dataset", {
            get() { return elementDataset(this); }, enumerable: true, configurable: true,
        });
    }

    const canvasContexts = new WeakMap();
    const canvasReceivers = new WeakMap();
    const canvasFilters = new WeakMap();
    const imageDataStates = new WeakMap();
    const stringifyJson = JSON.stringify;

    function canvasInteger(value, min, max) {
        const integer = Math.trunc(+value);
        if (!Number.isFinite(integer) || integer < min || integer > max) {
            throw new TypeError("Canvas coordinate is outside its integer range");
        }
        return integer;
    }

    function imageDataColorSpace(settings) {
        const colorSpace = settings?.colorSpace === undefined ? "srgb" : domString(settings.colorSpace);
        if (colorSpace !== "srgb" && colorSpace !== "display-p3") throw new TypeError("Invalid image color space");
        const pixelFormat = settings?.pixelFormat === undefined ? "rgba-unorm8" : domString(settings.pixelFormat);
        if (pixelFormat === "rgba-float16") throw new DOMException("Float16 image data is unavailable", "NotSupportedError");
        if (pixelFormat !== "rgba-unorm8") throw new TypeError("Invalid image pixel format");
        return colorSpace;
    }

    class ImageData {
        constructor(dataOrWidth, widthOrHeight, heightOrSettings, settings) {
            if (arguments.length < 2) throw new TypeError("Expected image dimensions");
            const dimension = value => (+value) >>> 0;
            let data, width, height, colorSpace;
            if (dataOrWidth instanceof Uint8ClampedArray) {
                data = dataOrWidth;
                width = dimension(widthOrHeight);
                height = heightOrSettings === undefined ? data.length / (width * 4) : dimension(heightOrSettings);
                colorSpace = imageDataColorSpace(settings);
                if (!data.length || data.length % 4) {
                    throw new DOMException("Image data must contain whole pixels", "InvalidStateError");
                }
                if (!width || !height || !Number.isInteger(height) || width * height * 4 !== data.length) {
                    throw new DOMException("Image data length does not match its dimensions", "IndexSizeError");
                }
            } else {
                if (ArrayBuffer.isView(dataOrWidth)) throw new TypeError("Expected Uint8ClampedArray image data");
                width = dimension(dataOrWidth);
                height = dimension(widthOrHeight);
                colorSpace = imageDataColorSpace(heightOrSettings);
                if (!width || !height) throw new DOMException("Image data is empty", "IndexSizeError");
                data = new Uint8ClampedArray(width * height * 4);
            }
            imageDataStates.set(this, {data, width, height, colorSpace});
        }
        get data() { return identity(this, imageDataStates).data; }
        get width() { return identity(this, imageDataStates).width; }
        get height() { return identity(this, imageDataStates).height; }
        get colorSpace() { return identity(this, imageDataStates).colorSpace; }
        get pixelFormat() { identity(this, imageDataStates); return "rgba-unorm8"; }
    }

    class CanvasFilter {
        constructor(filters) {
            const css = native("canvasFilter", stringifyJson(Array.from(filters,
                filter => Object.entries(filter).map(([name, value]) => [name, domString(value)]))));
            if (css === null) throw new TypeError("Unsupported canvas filter");
            canvasFilters.set(this, css);
        }
    }

    const canvas2dPrototype = {
        get canvas() { return wrapNode(identity(this, canvasReceivers)); },
        getImageData(sx, sy, sw, sh, settings = {}) {
            const id = identity(this, canvasReceivers);
            const rect = [sx, sy, sw, sh].map(value => canvasInteger(value, -2147483648, 2147483647));
            const colorSpace = imageDataColorSpace(settings);
            const buffer = native("canvas", id, "getImageData", ...rect, colorSpace === "display-p3");
            if (buffer === "RangeError") throw new RangeError("Image data is too large");
            if (typeof buffer === "string") throw new DOMException("Cannot read canvas pixels", buffer);
            return new ImageData(new Uint8ClampedArray(buffer), Math.abs(rect[2]), Math.abs(rect[3]), {colorSpace});
        },
        drawImage(image, ...dimensions) {
            if (![2, 4, 8].includes(dimensions.length)) throw new TypeError("Invalid drawImage arguments");
            const canvas = identity(this, canvasReceivers);
            const value = typedStyleValues.get(image);
            if (value?.image) {
                if (value.url === null || !native("canvas", canvas, "drawCssImage", value.url, ...dimensions.map(number))) {
                    throw new DOMException("Image unavailable", "InvalidStateError");
                }
            } else {
                native("canvas", canvas, "drawImage", identity(image, nodeIds), ...dimensions.map(number));
            }
        },
        arc(x, y, radius, start, end, counterclockwise = false) {
            if (radius < 0) throw new DOMException("Arc radius is negative", "IndexSizeError");
            native("canvas", identity(this, canvasReceivers), "arc",
                number(x), number(y), number(radius), number(start), number(end), Boolean(counterclockwise));
        },
        setTransform(...args) {
            const defaults = [1, 0, 0, 1, 0, 0];
            const values = args.length <= 1
                ? ["a", "b", "c", "d", "e", "f"].map((key, index) => number(args[0]?.[key] ?? defaults[index]))
                : defaults.map((_, index) => number(args[index]));
            if (values.every(Number.isFinite)) native("canvas", identity(this, canvasReceivers), "setTransform", ...values);
        }
    };

    for (const [name, arity] of Object.entries({
        fillRect: 4, strokeRect: 4, clearRect: 4, save: 0, restore: 0, reset: 0,
        translate: 2, scale: 2, rotate: 1, transform: 6, resetTransform: 0,
        beginPath: 0, closePath: 0, moveTo: 2, lineTo: 2, rect: 4, fill: 0, stroke: 0, clip: 0
    })) {
        Object.defineProperty(canvas2dPrototype, name, {
            value(...args) {
                const id = identity(this, canvasReceivers);
                if (args.length < arity) throw new TypeError("Too few arguments");
                const values = args.slice(0, arity).map(number);
                if (values.every(Number.isFinite)) native("canvas", id, name, ...values);
            },
            writable: true, configurable: true
        });
    }

    for (const name of ["fillText", "strokeText"]) {
        Object.defineProperty(canvas2dPrototype, name, {
            value(text, x, y, maxWidth) {
                const id = identity(this, canvasReceivers);
                if (arguments.length < 3) throw new TypeError("Too few arguments");
                const values = arguments.length === 3 ? [number(x), number(y)] : [number(x), number(y), number(maxWidth)];
                if (values.every(Number.isFinite)) native("canvas", id, name, domString(text), ...values);
            },
            writable: true, configurable: true
        });
    }

    for (const [name, convert] of Object.entries({
        fillStyle: domString, strokeStyle: domString, font: domString, globalAlpha: number,
        lineWidth: number, globalCompositeOperation: domString, imageSmoothingEnabled: Boolean,
        imageSmoothingQuality: domString, shadowColor: domString, shadowBlur: number,
        shadowOffsetX: number, shadowOffsetY: number,
        filter: value => canvasFilters.get(value) ?? domString(value)
    })) {
        const suffix = name[0].toUpperCase() + name.slice(1);
        Object.defineProperty(canvas2dPrototype, name, {
            get() { return native("canvas", identity(this, canvasReceivers), "get" + suffix); },
            set(value) { native("canvas", identity(this, canvasReceivers), "set" + suffix, convert(value)); },
            configurable: true
        });
    }

    const canvasPrototype = {
        __proto__: nodePrototype,
        get width() { return native("canvas", identity(this, nodeIds), "getWidth"); },
        set width(value) { native("canvas", identity(this, nodeIds), "setWidth", number(value) >>> 0); },
        get height() { return native("canvas", identity(this, nodeIds), "getHeight"); },
        set height(value) { native("canvas", identity(this, nodeIds), "setHeight", number(value) >>> 0); },
        getContext(type, options) {
            const id = identity(this, nodeIds);
            if (domString(type) !== "2d") return null;
            if (options?.colorSpace != null && options.colorSpace !== "srgb") {
                throw new DOMException("Canvas color space is unavailable", "NotSupportedError");
            }
            if (!native("canvas", id, "getContext", options?.alpha === undefined || Boolean(options.alpha))) return null;
            let context = canvasContexts.get(this);
            if (context === undefined) {
                context = create(canvas2dPrototype);
                canvasReceivers.set(context, id);
                canvasContexts.set(this, context);
            }
            return context;
        },
        toDataURL(type = "image/png", quality) {
            const result = native("canvas", identity(this, nodeIds), "toDataURL", domString(type), typeof quality === "number" ? quality : NaN);
            if (result === "SecurityError") throw new DOMException("The canvas is not origin-clean", result);
            return result ?? "data:,";
        }
    };

    const iframePrototype = {
        __proto__: nodePrototype,
        get src() {
            const value = this.getAttribute("src");
            if (value === null) return "";
            try { return parseUrl(value, native("windowURL")).href; }
            catch { return value; }
        },
        set src(value) { this.setAttribute("src", domString(value)); },
        get srcdoc() { return this.getAttribute("srcdoc") ?? ""; },
        set srcdoc(value) { this.setAttribute("srcdoc", domString(value)); },
        get contentWindow() {
            return wrapWindow(native("frameWindow", identity(this, nodeIds)));
        },
        get contentDocument() {
            return wrapIframeDocument(native("iframeContentDocument", identity(this, nodeIds)));
        }
    };

    const imagePrototype = {
        get src() {
            const value = this.getAttribute("src");
            if (value === null) return "";
            try { return parseUrl(value, native("windowURL")).href; }
            catch { return value; }
        },
        set src(value) { this.setAttribute("src", domString(value)); },
        get currentSrc() { return native("imageProperty", identity(this, nodeIds), "currentSrc"); },
        get complete() { return native("imageProperty", identity(this, nodeIds), "complete"); },
        get naturalWidth() { return native("imageProperty", identity(this, nodeIds), "naturalWidth"); },
        get naturalHeight() { return native("imageProperty", identity(this, nodeIds), "naturalHeight"); },
    };

    function copyMembers(target, source, names) {
        for (const name of names) Object.defineProperty(target, name, Object.getOwnPropertyDescriptor(source, name));
    }
    const sharedNodes = ["isConnected", "cloneNode", "nodeType", "nodeName", "parentNode", "parentElement",
        "previousSibling", "nextSibling", "childNodes", "firstChild", "lastChild", "ownerDocument", "removeChild", "insertBefore",
        "textContent", "appendChild"];
    const parentNodes = ["children", "firstElementChild", "lastElementChild", "querySelector",
        "querySelectorAll", "append", "replaceChildren"];
    copyMembers(Node.prototype, nodePrototype, sharedNodes);
    copyMembers(DocumentFragment.prototype, nodePrototype, parentNodes);
    copyMembers(CharacterData.prototype, nodePrototype, ["remove"]);
    const inheritedMembers = new Set([...sharedNodes, "addEventListener", "removeEventListener"]);
    copyMembers(Element.prototype, nodePrototype,
        Object.getOwnPropertyNames(nodePrototype).filter(name => !inheritedMembers.has(name)));
    copyMembers(HTMLCanvasElement.prototype, canvasPrototype, Object.getOwnPropertyNames(canvasPrototype));
    copyMembers(HTMLIFrameElement.prototype, iframePrototype, Object.getOwnPropertyNames(iframePrototype));
    copyMembers(HTMLImageElement.prototype, imagePrototype, Object.getOwnPropertyNames(imagePrototype));
    for (const iface of [EventTarget, Node, Element, HTMLElement, MathMLElement, SVGElement, SVGGraphicsElement,
                         SVGGeometryElement, SVGSVGElement, DOMPointReadOnly, DOMPoint, DOMRectReadOnly, DOMRect,
                         DOMMatrixReadOnly, DOMMatrix, SVGClipPathElement, SVGAnimatedEnumeration, SVGPatternElement, SVGGradientElement,
                         SVGAnimatedTransformList, SVGTransformList, SVGTransform,
                         HTMLCanvasElement, HTMLDetailsElement, HTMLDialogElement,
                         HTMLIFrameElement, HTMLImageElement, HTMLInputElement, HTMLLinkElement, HTMLObjectElement, HTMLTemplateElement,
                         HTMLTextAreaElement, HTMLScriptElement, DOMTokenList,
                         CharacterData, Text, Comment, DocumentFragment, Document]) {
        Object.defineProperty(iface.prototype, Symbol.toStringTag, {value: iface.name, configurable: true});
    }

    function elementShadowHostId(receiver) {
        const id = identity(receiver, nodeIds);
        if (native("nodeType", id) !== 1) throw new TypeError("Illegal invocation");
        return id;
    }

    Object.defineProperties(Element.prototype, Object.getOwnPropertyDescriptors({
        attachShadow(options) {
            const id = elementShadowHostId(this);
            if (options === null || (typeof options !== "object" && typeof options !== "function")) {
                throw new TypeError("Expected ShadowRootInit");
            }
            const clonable = Boolean(options.clonable);
            const delegatesFocus = Boolean(options.delegatesFocus);
            const mode = domString(options.mode);
            if (mode !== "open" && mode !== "closed") throw new TypeError("Invalid shadow root mode");
            const serializable = Boolean(options.serializable);
            const slot = options.slotAssignment;
            const slotAssignment = slot === undefined ? "named" : domString(slot);
            if (slotAssignment !== "named" && slotAssignment !== "manual") {
                throw new TypeError("Invalid shadow root slot assignment");
            }
            const root = native("attachShadow", id, mode, delegatesFocus, clonable, serializable, slotAssignment);
            if (root === null) throw new DOMException("Cannot attach a shadow root to this element", "NotSupportedError");
            return wrapNode(root);
        },
        get shadowRoot() {
            return wrapNode(native("elementShadowRoot", elementShadowHostId(this)));
        }
    }));

    function hitTestCoordinate(value) {
        const coordinate = +value;
        if (!Number.isFinite(coordinate)) throw new TypeError("Expected a finite coordinate");
        return coordinate;
    }

    function shadowRootProperty(receiver, name) {
        const value = native("shadowRootProperty", identity(receiver, nodeIds), name);
        if (value === null) throw new TypeError("Illegal invocation");
        return value;
    }

    class ShadowRoot extends DocumentFragment {
        constructor() { throw new TypeError("Illegal constructor"); }
    }
    Object.defineProperties(ShadowRoot.prototype, Object.getOwnPropertyDescriptors({
        get host() { return wrapNode(shadowRootProperty(this, "host")); },
        get mode() { return shadowRootProperty(this, "mode"); },
        get delegatesFocus() { return shadowRootProperty(this, "delegatesFocus"); },
        get clonable() { return shadowRootProperty(this, "clonable"); },
        get serializable() { return shadowRootProperty(this, "serializable"); },
        get slotAssignment() { return shadowRootProperty(this, "slotAssignment"); },
        get activeElement() {
            shadowRootProperty(this, "host");
            return wrapNode(native("shadowActiveElement", identity(this, nodeIds)));
        },
        elementsFromPoint(x, y) {
            shadowRootProperty(this, "host");
            const id = identity(this, nodeIds);
            return native("hitTestAll", hitTestCoordinate(x), hitTestCoordinate(y), id).map(wrapNode);
        },
        get styleSheets() {
            shadowRootProperty(this, "host");
            return shadowStyleSheets(this);
        },
        get adoptedStyleSheets() {
            shadowRootProperty(this, "host");
            return adoptedStyleSheetsRecord(this, identity(this, nodeIds)).proxy;
        },
        set adoptedStyleSheets(sheets) {
            shadowRootProperty(this, "host");
            setAdoptedStyleSheets(this, identity(this, nodeIds), sheets);
        },
        get innerHTML() {
            shadowRootProperty(this, "host");
            return native("innerHTML", identity(this, nodeIds));
        },
        set innerHTML(value) {
            requireWritableSvgUseNode(this);
            shadowRootProperty(this, "host");
            native("setInnerHTML", identity(this, nodeIds), value === null ? "" : domString(value));
        }
    }));
    Object.defineProperty(ShadowRoot.prototype, Symbol.toStringTag, { value: "ShadowRoot", configurable: true });

    function wrapNode(id) {
        if (id === null) return null;
        if (id === documentId()) return document;
        let wrapper = apply(mapGet, nodes, [id]);
        if (wrapper === undefined) {
            const type = native("nodeType", id);
            let prototype = Node.prototype;
            if (type === 1) {
                const ns = native("namespaceURI", id);
                if (ns === "http://www.w3.org/1999/xhtml") {
                    const tag = native("localName", id);
                    prototype = tag === "canvas" ? HTMLCanvasElement.prototype :
                        tag === "details" ? HTMLDetailsElement.prototype :
                        tag === "dialog" ? HTMLDialogElement.prototype :
                        tag === "iframe" ? HTMLIFrameElement.prototype :
                        tag === "img" ? HTMLImageElement.prototype :
                        tag === "input" ? HTMLInputElement.prototype :
                        tag === "textarea" ? HTMLTextAreaElement.prototype :
                        tag === "link" ? HTMLLinkElement.prototype :
                        tag === "script" ? HTMLScriptElement.prototype :
                        tag === "template" ? HTMLTemplateElement.prototype :
                        tag === "object" ? HTMLObjectElement.prototype : HTMLElement.prototype;
                } else if (ns === "http://www.w3.org/2000/svg") {
                    const tag = native("localName", id);
                    prototype = tag === "clipPath" ? SVGClipPathElement.prototype :
                        tag === "pattern" ? SVGPatternElement.prototype :
                        tag === "linearGradient" || tag === "radialGradient" ? SVGGradientElement.prototype :
                        tag === "svg" ? SVGSVGElement.prototype :
                        svgGeometryTags.has(tag) ? SVGGeometryElement.prototype :
                        svgGraphicsTags.has(tag) ? SVGGraphicsElement.prototype : SVGElement.prototype;
                } else if (ns === "http://www.w3.org/1998/Math/MathML") {
                    prototype = MathMLElement.prototype;
                } else {
                    prototype = Element.prototype;
                }
            } else if (type === 11) {
                prototype = native("shadowRootProperty", id, "host") === null ?
                    DocumentFragment.prototype : ShadowRoot.prototype;
            } else if (type === 3 || type === 4) {
                prototype = Text.prototype;
            } else if (type === 8) {
                prototype = Comment.prototype;
            } else if (type === 7) {
                prototype = CharacterData.prototype;
            }
            wrapper = create(prototype);
            nodeIds.set(wrapper, id);
            if (prototype === HTMLDetailsElement.prototype) detailsIds.set(wrapper, id);
            if (prototype === HTMLDialogElement.prototype) dialogIds.set(wrapper, id);
            if (prototype === HTMLLinkElement.prototype) linkIds.set(wrapper, id);
            if (prototype === HTMLScriptElement.prototype) scriptIds.set(wrapper, id);
            apply(mapSet, nodes, [id, wrapper]);
        }
        return wrapper;
    }

    let readiness = "loading";
    const listeners = [];
    const broadcastChannelStates = new WeakMap();
    const broadcastReceivers = new Map();

    const eventStates = new WeakMap();
    const animationIds = new WeakMap();
    const animationEffects = new WeakMap();
    const animations = new Map();

    class Event {
        constructor(type, options = {}) {
            eventStates.set(this, {
                type: domString(type), target: null, currentTarget: null, eventPhase: 0,
                bubbles: Boolean(options?.bubbles), composed: Boolean(options?.composed),
                cancelable: Boolean(options?.cancelable), isTrusted: false,
                timeStamp: performance.now(), path: [], stopped: false,
                immediate: false, defaultPrevented: false, passive: false
            });
        }
        get type() { return identity(this, eventStates).type; }
        get target() { return identity(this, eventStates).target; }
        get currentTarget() { return identity(this, eventStates).currentTarget; }
        get eventPhase() { return identity(this, eventStates).eventPhase; }
        get bubbles() { return identity(this, eventStates).bubbles; }
        get cancelable() { return identity(this, eventStates).cancelable; }
        get composed() { return identity(this, eventStates).composed; }
        get isTrusted() { return identity(this, eventStates).isTrusted; }
        get timeStamp() { return identity(this, eventStates).timeStamp; }
        get defaultPrevented() { return identity(this, eventStates).defaultPrevented; }
        composedPath() { return identity(this, eventStates).path.slice(); }
        stopPropagation() { identity(this, eventStates).stopped = true; }
        stopImmediatePropagation() {
            const state = identity(this, eventStates);
            state.stopped = true;
            state.immediate = true;
        }
        preventDefault() {
            const state = identity(this, eventStates);
            if (state.cancelable && !state.passive) state.defaultPrevented = true;
        }
    }

    const messageEventStates = new WeakMap();

    class MessageEvent extends Event {
        constructor(type, options = {}) {
            if (arguments.length === 0) throw new TypeError("Expected an event type");
            super(type, options);
            const data = options?.data ?? null;
            const origin = options?.origin;
            const source = options?.source ?? null;
            if (source !== null && source !== window && !windowIds.has(source)) {
                throw new TypeError("Invalid message event source");
            }
            messageEventStates.set(this, {
                data, source, origin: origin === undefined ? "" : domString(origin).toWellFormed()
            });
        }
        get data() { return identity(this, messageEventStates).data; }
        get origin() { return identity(this, messageEventStates).origin; }
        get source() { return identity(this, messageEventStates).source; }
    }

    const mediaQueries = new Map();
    const mediaQueryStates = new WeakMap();
    const mediaQueryToken = {};

    class MediaQueryList {
        constructor(token, id, media, matches) {
            if (token !== mediaQueryToken) throw new TypeError("Illegal constructor");
            mediaQueryStates.set(this, { id, media, matches });
        }
        get media() { return identity(this, mediaQueryStates).media; }
        get matches() {
            const state = identity(this, mediaQueryStates);
            return native("mediaQueryMatches", state.id) ?? state.matches;
        }
        addEventListener(type, callback, options) { addListener(this, type, callback, options); }
        removeEventListener(type, callback, options) { removeListener(this, type, callback, options); }
        addListener(callback) { this.addEventListener("change", callback); }
        removeListener(callback) { this.removeEventListener("change", callback); }
    }

    class MediaQueryListEvent extends Event {
        constructor(type, options = {}) {
            super(type, options);
            const state = identity(this, eventStates);
            state.media = domString(options?.media ?? "");
            state.matches = Boolean(options?.matches);
        }
        get media() { return identity(this, eventStates).media; }
        get matches() { return identity(this, eventStates).matches; }
    }

    function matchMedia(query) {
        if (arguments.length === 0) throw new TypeError("Expected a media query");
        const [id, media, matches] = native("matchMedia", domString(query));
        const list = new MediaQueryList(mediaQueryToken, id, media, matches);
        mediaQueries.set(id, list);
        return list;
    }

    class AnimationEvent extends Event {
        constructor(type, options = {}) {
            super(type, options);
            const state = identity(this, eventStates);
            state.animationName = domString(options?.animationName ?? "");
            state.elapsedTime = number(options?.elapsedTime ?? 0);
            state.pseudoElement = domString(options?.pseudoElement ?? "");
            state.animation = options?.animation ?? null;
        }
        get animationName() { return identity(this, eventStates).animationName; }
        get elapsedTime() { return identity(this, eventStates).elapsedTime; }
        get pseudoElement() { return identity(this, eventStates).pseudoElement; }
        get animation() { return identity(this, eventStates).animation; }
    }

    class TransitionEvent extends Event {
        constructor(type, options = {}) {
            super(type, options);
            const state = identity(this, eventStates);
            state.propertyName = domString(options?.propertyName ?? "");
            state.elapsedTime = number(options?.elapsedTime ?? 0);
            state.pseudoElement = domString(options?.pseudoElement ?? "");
        }
        get propertyName() { return identity(this, eventStates).propertyName; }
        get elapsedTime() { return identity(this, eventStates).elapsedTime; }
        get pseudoElement() { return identity(this, eventStates).pseudoElement; }
    }

    const toggleEventStates = new WeakMap();
    class ToggleEvent extends Event {
        constructor(type, options = {}) {
            super(type, options);
            const { oldState = "", newState = "", source = null } = options ?? {};
            if (source !== null && !(source instanceof Element)) throw new TypeError("Expected an Element source");
            toggleEventStates.set(this, { oldState: domString(oldState), newState: domString(newState), source });
        }
        get oldState() { return identity(this, toggleEventStates).oldState; }
        get newState() { return identity(this, toggleEventStates).newState; }
        get source() { return identity(this, toggleEventStates).source; }
    }
    Object.defineProperty(ToggleEvent.prototype, Symbol.toStringTag, {value: "ToggleEvent", configurable: true});

    function animationProperty(animation, name) {
        return native("animationGet", identity(animation, animationIds), name);
    }

    function changeAnimation(animation, operation, value) {
        const result = native("animationChange", identity(animation, animationIds), operation, value);
        if (result === "TypeError") throw new TypeError("Invalid animation time");
        if (result !== null) throw new DOMException("Animation operation failed", result);
    }

    const timelineToken = {};
    const timelineRecords = new WeakMap();
    const animationTimelines = new WeakMap();
    const documentTimelines = new WeakMap();

    class AnimationTimeline {
        constructor(token) {
            if (token !== timelineToken) throw new TypeError("Illegal constructor");
        }
        get currentTime() {
            const {owner, origin} = identity(this, timelineRecords);
            if (owner === document) return native("documentTimelineTime") - origin;
            const child = iframeDocumentState.get(owner);
            return child === undefined ? null : native("iframeDocumentTimelineTime", child.generation);
        }
    }

    class DocumentTimeline extends AnimationTimeline {
        constructor(options = {}) {
            super(timelineToken);
            const origin = number(options?.originTime ?? 0);
            if (!Number.isFinite(origin)) throw new TypeError("Invalid timeline origin");
            timelineRecords.set(this, {owner: document, origin});
        }
    }

    for (const iface of [AnimationTimeline, DocumentTimeline]) {
        Object.defineProperty(iface.prototype, Symbol.toStringTag, {value: iface.name, configurable: true});
    }

    function timelineForDocument(owner) {
        let timeline = documentTimelines.get(owner);
        if (timeline === undefined) {
            timeline = create(DocumentTimeline.prototype);
            timelineRecords.set(timeline, {owner, origin: 0});
            documentTimelines.set(owner, timeline);
        }
        return timeline;
    }

    const animationToken = {};
    const readyPromises = new WeakMap();
    const finishedPromises = new Map();
    const withResolvers = Promise.withResolvers.bind(Promise);

    const viewTransitionToken = {};
    const viewTransitions = new Map();
    const viewTransitionStates = new WeakMap();
    const viewTransitionTypeStates = new WeakMap();
    const promiseThen = Promise.prototype.then;
    const resolvePromise = Promise.resolve.bind(Promise);

    function updateViewTransitionTypes(state) {
        native("viewTransitionTypes", state.id, ...state.values);
    }

    class ViewTransitionTypeSet {
        constructor(token, id, values) {
            if (token !== viewTransitionToken) throw new TypeError("Illegal constructor");
            viewTransitionTypeStates.set(this, { id, values });
        }
        get size() { return identity(this, viewTransitionTypeStates).values.size; }
        has(value) { return identity(this, viewTransitionTypeStates).values.has(domString(value)); }
        add(value) {
            const state = identity(this, viewTransitionTypeStates);
            const type = domString(value);
            if (!state.values.has(type)) {
                state.values.add(type);
                updateViewTransitionTypes(state);
            }
            return this;
        }
        delete(value) {
            const state = identity(this, viewTransitionTypeStates);
            if (!state.values.delete(domString(value))) return false;
            updateViewTransitionTypes(state);
            return true;
        }
        clear() {
            const state = identity(this, viewTransitionTypeStates);
            if (state.values.size === 0) return;
            state.values.clear();
            updateViewTransitionTypes(state);
        }
        values() { return identity(this, viewTransitionTypeStates).values.values(); }
        keys() { return identity(this, viewTransitionTypeStates).values.keys(); }
        entries() { return identity(this, viewTransitionTypeStates).values.entries(); }
        [Symbol.iterator]() { return this.values(); }
        forEach(callback, receiver) {
            const state = identity(this, viewTransitionTypeStates);
            if (typeof callback !== "function") throw new TypeError("Expected a callback");
            state.values.forEach(value => apply(callback, receiver, [value, value, this]));
        }
    }

    class ViewTransition {
        constructor(token, state) {
            if (token !== viewTransitionToken) throw new TypeError("Illegal constructor");
            viewTransitionStates.set(this, state);
        }
        get updateCallbackDone() { return identity(this, viewTransitionStates).updateDone.promise; }
        get ready() { return identity(this, viewTransitionStates).ready.promise; }
        get finished() { return identity(this, viewTransitionStates).finished.promise; }
        get types() { return identity(this, viewTransitionStates).types; }
        get transitionRoot() { return identity(this, viewTransitionStates).transitionRoot; }
        waitUntil(value) {
            const state = identity(this, viewTransitionStates);
            if (arguments.length === 0) throw new TypeError("Expected a promise");
            const promise = resolvePromise(value);
            if (!state.ended && native("viewTransitionHold", state.id, promise)) {
                const release = () => { native("viewTransitionRelease", state.id); };
                apply(promiseThen, promise, [release, release]);
            }
        }
        skipTransition() {
            const state = identity(this, viewTransitionStates);
            if (!state.ended && native("viewTransitionSkip", state.id)) {
                skipViewTransition(state, new DOMException("Transition was skipped", "AbortError"));
            }
        }
    }

    Object.defineProperty(ViewTransition.prototype, Symbol.toStringTag, {
        value: "ViewTransition", configurable: true
    });

    const pageTransitionEventStates = new WeakMap();

    class PageTransitionEvent extends Event {
        constructor(type, options = {}) {
            if (arguments.length === 0) throw new TypeError("Expected an event type");
            super(type, options);
            pageTransitionEventStates.set(this, Boolean(options?.persisted));
        }
        get persisted() { return identity(this, pageTransitionEventStates); }
    }
    Object.defineProperty(PageTransitionEvent.prototype, Symbol.toStringTag, {
        value: "PageTransitionEvent", configurable: true
    });

    const navigationToken = {};
    const navigationEntryUrls = new WeakMap();
    const navigationActivationStates = new WeakMap();
    let currentNavigationEntry;
    let documentNavigationActivation = null;

    class NavigationHistoryEntry extends EventTarget {
        constructor(token, url) {
            if (token !== navigationToken) throw new TypeError("Illegal constructor");
            super();
            navigationEntryUrls.set(this, url);
        }
        get url() { return identity(this, navigationEntryUrls); }
        get sameDocument() {
            identity(this, navigationEntryUrls);
            return this === currentNavigationEntry;
        }
    }

    class NavigationActivation {
        constructor(token, entry, from, navigationType) {
            if (token !== navigationToken) throw new TypeError("Illegal constructor");
            navigationActivationStates.set(this, {entry, from, navigationType});
        }
        get entry() { return identity(this, navigationActivationStates).entry; }
        get from() { return identity(this, navigationActivationStates).from; }
        get navigationType() { return identity(this, navigationActivationStates).navigationType; }
    }

    class Navigation extends EventTarget {
        constructor(token) {
            if (token !== navigationToken) throw new TypeError("Illegal constructor");
            super();
        }
        get activation() {
            if (this !== navigation) throw new TypeError("Illegal invocation");
            return documentNavigationActivation;
        }
        get currentEntry() {
            if (this !== navigation) throw new TypeError("Illegal invocation");
            const url = native("windowLocationURL");
            if (url === "about:blank") return null;
            currentNavigationEntry ??= new NavigationHistoryEntry(navigationToken, url);
            return currentNavigationEntry;
        }
    }

    const navigation = new Navigation(navigationToken);
    const pageRevealTransitions = new WeakMap();
    const pageSwapStates = new WeakMap();

    function navigationViewTransition(init) {
        const transition = init?.viewTransition ?? null;
        if (transition !== null) identity(transition, viewTransitionStates);
        return transition;
    }

    class PageRevealEvent extends Event {
        constructor(type, init = {}) {
            super(type, init);
            pageRevealTransitions.set(this, navigationViewTransition(init));
        }
        get viewTransition() { return identity(this, pageRevealTransitions); }
    }

    class PageSwapEvent extends Event {
        constructor(type, init = {}) {
            super(type, init);
            const transition = navigationViewTransition(init);
            const activation = init?.activation ?? null;
            if (activation !== null) identity(activation, navigationActivationStates);
            pageSwapStates.set(this, {transition, activation});
        }
        get viewTransition() { return identity(this, pageSwapStates).transition; }
        get activation() { return identity(this, pageSwapStates).activation; }
    }

    function installNavigationActivation([fromUrl, _destination, navigationType]) {
        const from = fromUrl === null ? null : new NavigationHistoryEntry(navigationToken, fromUrl);
        documentNavigationActivation = new NavigationActivation(navigationToken, navigation.currentEntry, from, navigationType);
    }

    function navigationViewTransitionEvent(phase, [transitionPayload, activationPayload]) {
        let activation = null;
        if (activationPayload !== null) {
            const [, destination, navigationType] = activationPayload;
            const entry = new NavigationHistoryEntry(navigationToken, destination);
            activation = new NavigationActivation(navigationToken, entry, navigation.currentEntry, navigationType);
        }
        let transition = null;
        let state;
        if (transitionPayload !== null) {
            const [id, suppliedTypes] = transitionPayload;
            const types = new Set(suppliedTypes);
            state = {
                id, transitionRoot: document.documentElement, update: null, updateQueued: true, ended: false,
                updateDone: withResolvers(), ready: withResolvers(), finished: withResolvers(),
                types: new ViewTransitionTypeSet(viewTransitionToken, id, types)
            };
            transition = new ViewTransition(viewTransitionToken, state);
            viewTransitions.set(id, transition);
            state.updateDone.resolve();
            if (phase === "pageswap") apply(promiseThen, state.ready.promise, [undefined, () => {}]);
        }
        const event = phase === "pagereveal" ? new PageRevealEvent(phase, { viewTransition: transition })
            : new PageSwapEvent(phase, { viewTransition: transition, activation });
        identity(event, eventStates).isTrusted = true;
        dispatch(phase, window, event);
        if (phase === "pagereveal" && state !== undefined) {
            queueMicrotask(() => activateSettledViewTransition(state));
        }
    }

    // CSS View Transitions leaves the update deadline to the user agent.
    const viewTransitionUpdateTimeout = 4000;

    function cancelViewTransitionUpdateTimeout(state) {
        if (state.updateTimer === undefined) return;
        clearTimeout(state.updateTimer);
        state.updateTimer = undefined;
    }

    function queueViewTransitionUpdate(state) {
        if (state.updateQueued) return;
        state.updateQueued = true;
        setTimeout(() => {
            const update = state.update;
            state.update = null;
            if (update === null) {
                state.updateDone.resolve();
                return;
            }
            let result;
            try { result = apply(update, undefined, []); }
            catch (reason) { state.updateDone.reject(reason); return; }
            if (!state.ended) {
                state.updateTimer = setTimeout(() => {
                    state.updateTimer = undefined;
                    if (native("viewTransitionTimeout", state.id)) {
                        skipViewTransition(state, new DOMException("Transition update timed out", "TimeoutError"));
                    }
                }, viewTransitionUpdateTimeout);
            }
            apply(promiseThen, resolvePromise(result), [
                () => state.updateDone.resolve(), state.updateDone.reject
            ]);
        }, 0);
    }

    function skipViewTransition(state, reason) {
        if (state.ended) return;
        cancelViewTransitionUpdateTimeout(state);
        state.ended = true;
        viewTransitions.delete(state.id);
        state.ready.reject(reason);
        queueViewTransitionUpdate(state);
        // A rendering-time skip can arrive after the update reaction ran.
        apply(promiseThen, state.updateDone.promise, [state.finished.resolve, state.finished.reject]);
    }

    function activateSettledViewTransition(state) {
        if (state.ended) return;
        const error = native("viewTransitionActivate", state.id);
        if (error === undefined) {
            setTimeout(() => activateSettledViewTransition(state), 0);
        } else if (error === null) {
            state.ready.resolve();
        } else {
            skipViewTransition(state, new DOMException("Transition was skipped", error));
        }
    }

    function startViewTransition(owner, options, frameDoc = null) {
        let update = null;
        let types = new Set();
        if (typeof options === "function") {
            update = options;
        } else if (options != null) {
            if (typeof options !== "object") throw new TypeError("Expected view transition options");
            const supplied = options.types;
            if (supplied != null) {
                for (const type of supplied) types.add(domString(type));
            }
            update = options.update ?? null;
            if (update !== null && typeof update !== "function") throw new TypeError("Expected an update callback");
        }
        const transitionRoot = frameDoc === null
            ? wrapNode(owner ?? native("documentElement")) : frameDoc.documentElement;
        const started = frameDoc === null
            ? native("viewTransitionStart", owner, ...types)
            : native("iframeViewTransitionStart", identity(frameDoc, iframeDocumentState).generation, ...types);
        if (started === null) throw new DOMException("The frame document is unavailable", "InvalidStateError");
        const [id, skippedId, skippedReason, detached] = started;
        const state = {
            id, transitionRoot, update, updateQueued: false, ended: false,
            updateDone: withResolvers(), ready: withResolvers(), finished: withResolvers(),
            types: new ViewTransitionTypeSet(viewTransitionToken, id, types)
        };
        const transition = new ViewTransition(viewTransitionToken, state);
        viewTransitions.set(id, transition);
        const skipped = viewTransitions.get(skippedId);
        if (skipped !== undefined) {
            skipViewTransition(identity(skipped, viewTransitionStates),
                new DOMException("Transition was skipped", skippedReason));
        }
        if (detached) {
            skipViewTransition(state, new DOMException("The frame was detached", "AbortError"));
            return transition;
        }
        apply(promiseThen, state.updateDone.promise, [
            () => {
                cancelViewTransitionUpdateTimeout(state);
                activateSettledViewTransition(state);
            },
            reason => {
                if (!state.ended) {
                    native("viewTransitionSkip", state.id);
                    skipViewTransition(state, reason);
                }
            }
        ]);
        return transition;
    }

    function activeViewTransition(owner) {
        return viewTransitions.get(native("viewTransitionActive", owner)) ?? null;
    }

    function viewTransitionLifecycle(phase, payload) {
        const [id, reason] = payload;
        const transition = viewTransitions.get(id);
        if (transition === undefined) return;
        const state = identity(transition, viewTransitionStates);
        if (phase === "view-transition-update") {
            queueViewTransitionUpdate(state);
        } else if (reason !== null) {
            skipViewTransition(state, new DOMException("Transition was skipped", reason));
        } else {
            state.ended = true;
            viewTransitions.delete(id);
            state.finished.resolve();
        }
    }

    function propertyName(name) {
        if (name === "cssFloat") return "float";
        if (name.startsWith("--")) return name;
        return name.replace(/[A-Z]/g, char => "-" + char.toLowerCase());
    }

    function effectTiming(options) {
        if (typeof options === "number") options = { duration: options };
        const specifiedDuration = options?.duration;
        const durationAuto = specifiedDuration === "auto" || specifiedDuration === undefined;
        const duration = durationAuto ? 0 : number(specifiedDuration);
        const delay = number(options?.delay ?? 0);
        const iterations = number(options?.iterations ?? 1);
        if (!(duration >= 0) || !Number.isFinite(delay) || !(iterations >= 0)) {
            throw new TypeError("Invalid animation timing");
        }
        if (number(options?.endDelay ?? 0) !== 0 || number(options?.iterationStart ?? 0) !== 0) {
            throw new DOMException("This effect timing is unavailable", "NotSupportedError");
        }
        return {
            duration: duration === Infinity ? "Infinity" : duration,
            durationAuto,
            delay, iterations: iterations === Infinity ? "Infinity" : iterations,
            easing: domString(options?.easing ?? "linear"),
            fill: domString(options?.fill ?? "auto"),
            direction: domString(options?.direction ?? "normal"),
            composite: domString(options?.composite ?? "replace"),
            pseudoElement: options?.pseudoElement == null ? null : domString(options.pseudoElement)
        };
    }

    function effectFrames(keyframes) {
        if (keyframes == null) return [];
        if (typeof keyframes !== "object" && typeof keyframes !== "function") {
            throw new TypeError("Keyframes must be an object");
        }
        const frames = [];
        const reserved = name => name === "offset" || name === "easing" || name === "composite";
        if (typeof keyframes[Symbol.iterator] === "function") {
            for (const frame of keyframes) {
                const properties = Object.entries(frame ?? {}).filter(([name]) => !reserved(name))
                    .map(([name, value]) => [propertyName(name), domString(value)]);
                frames.push({
                    offset: frame?.offset == null ? null : number(frame.offset),
                    easing: frame?.easing == null ? null : domString(frame.easing),
                    composite: frame?.composite == null ? null : domString(frame.composite),
                    properties
                });
            }
        } else {
            const byOffset = new Map();
            for (const [name, raw] of Object.entries(keyframes)) {
                if (reserved(name)) continue;
                const values = Array.isArray(raw) ? raw : [raw];
                for (const [index, value] of values.entries()) {
                    const offset = values.length === 1 ? 1 : index / (values.length - 1);
                    if (!byOffset.has(offset)) byOffset.set(offset, {
                        offset, easing: null, composite: null, properties: []
                    });
                    byOffset.get(offset).properties.push([propertyName(name), domString(value)]);
                }
            }
            frames.push(...Array.from(byOffset.values()).sort((a, b) => a.offset - b.offset));
            const list = value => Array.isArray(value) ? value : value == null ? [] : [value];
            const easings = list(keyframes.easing);
            const composites = list(keyframes.composite);
            const offsets = list(keyframes.offset);
            for (const [index, frame] of frames.entries()) {
                if (easings.length) frame.easing = domString(easings[index % easings.length]);
                if (composites.length) frame.composite = domString(composites[index % composites.length]);
                if (index < offsets.length && offsets[index] != null) frame.offset = number(offsets[index]);
            }
        }
        if (!frames.length) return frames;
        if (frames.at(-1).offset === null) frames.at(-1).offset = 1;
        if (frames[0].offset === null) frames[0].offset = 0;
        let left = 0;
        for (let right = 1; right < frames.length; right++) {
            if (frames[right].offset === null) continue;
            for (let index = left + 1; index < right; index++) {
                frames[index].offset = frames[left].offset + (frames[right].offset - frames[left].offset) *
                    (index - left) / (right - left);
            }
            left = right;
        }
        if (frames.some((frame, index) => !(frame.offset >= 0 && frame.offset <= 1) ||
            index > 0 && frame.offset < frames[index - 1].offset)) throw new TypeError("Invalid keyframe offset");
        return frames;
    }
    const keyframeEffectIds = new WeakMap();
    const detachedAuthoredEffects = new WeakMap();

    function timingDictionary([duration, delay, iterations, fill, direction, easing]) {
        return { delay, endDelay: 0, fill, iterationStart: 0, iterations, duration, direction, easing };
    }

    function optionalEffectDuration(timing) {
        if (timing === undefined || timing === null) return undefined;
        if (typeof timing !== "object" && typeof timing !== "function") throw new TypeError("Invalid effect timing");
        for (const name of ["delay", "direction", "easing", "endDelay", "fill", "iterationStart", "iterations"]) {
            if (timing[name] !== undefined) throw new DOMException("This timing update is unavailable", "NotSupportedError");
        }
        const duration = timing.duration;
        if (duration === undefined) return undefined;
        if (duration === "auto") throw new DOMException("Automatic duration is unavailable", "NotSupportedError");
        if (typeof duration !== "number" || !(duration >= 0)) throw new TypeError("Invalid animation duration");
        return duration;
    }

    function updateEffectDuration(animation, duration) {
        const id = identity(animation, animationIds);
        const wasFinished = animation.playState === "finished";
        changeAnimation(animation, "updateDuration", duration);
        if (wasFinished && animation.playState !== "finished" && finishedPromises.get(id)?.fulfilled) {
            finishedPromises.delete(id);
        }
    }

    function throwEffectError(error) {
        if (error === "TypeError") throw new TypeError("Invalid keyframe effect");
        throw new DOMException("Keyframe effect operation failed", error);
    }

    class KeyframeEffect {
        constructor(target, keyframes, options) {
            const id = native("keyframeEffectCreate", target === null ? null : identity(target, nodeIds),
                stringifyJson(effectFrames(keyframes)), stringifyJson(effectTiming(options)));
            if (typeof id !== "number") throwEffectError(id);
            keyframeEffectIds.set(this, id);
        }
        get target() { return wrapNode(native("keyframeEffectGet", identity(this, keyframeEffectIds), "target")); }
        set target(target) {
            const result = native("keyframeEffectTarget", identity(this, keyframeEffectIds),
                target === null ? null : identity(target, nodeIds));
            if (result !== null) throwEffectError(result);
        }
        get pseudoElement() { return native("keyframeEffectGet", identity(this, keyframeEffectIds), "pseudoElement"); }
        getKeyframes() { return parseJson(native("keyframeEffectGet", identity(this, keyframeEffectIds), "keyframes")); }
        getTiming() { return timingDictionary(native("keyframeEffectGet", identity(this, keyframeEffectIds), "timing")); }
        updateTiming(timing) {
            const id = identity(this, keyframeEffectIds);
            const duration = optionalEffectDuration(timing);
            if (duration === undefined) return;
            const owner = native("keyframeEffectGet", id, "owner");
            if (owner !== null) updateEffectDuration(wrapAnimation(owner), duration);
            else {
                const error = native("keyframeEffectDuration", id, duration);
                if (error !== null) throwEffectError(error);
            }
        }
    }

    class Animation {
        constructor(token, id) {
            if (token !== animationToken) {
                const timeline = id === undefined ? document.timeline : id;
                const timing = identity(timeline, timelineRecords);
                if (timing.owner !== document) throw new DOMException("Inactive animation timeline", "NotSupportedError");
                const result = native("animationFromEffect", identity(token, keyframeEffectIds));
                if (typeof result === "string") throwEffectError(result);
                const [handle, previous] = result;
                id = handle;
                if (previous !== null) animationEffects.set(wrapAnimation(previous), null);
                animationEffects.set(this, token);
                animationTimelines.set(this, timeline);
                animations.set(handle, this);
            }
            animationIds.set(this, id);
            // Native playback changes finish synchronously in BabyJS.
            readyPromises.set(this, resolvePromise(this));
        }
        get timeline() {
            identity(this, animationIds);
            return animationTimelines.get(this) ?? document.timeline;
        }
        get startTime() {
            return native("animationStartTime", identity(this, animationIds), identity(this.timeline, timelineRecords).origin);
        }
        set startTime(value) {
            if (value === null) throw new DOMException("Unresolved start time is unavailable", "NotSupportedError");
            const id = identity(this, animationIds);
            const wasFinished = this.playState === "finished";
            const result = native("animationStartTime", id, identity(this.timeline, timelineRecords).origin, number(value));
            if (result !== null) throwEffectError(result);
            if (wasFinished && this.playState !== "finished" && finishedPromises.get(id)?.fulfilled) {
                finishedPromises.delete(id);
            }
        }
        get currentTime() { return animationProperty(this, "currentTime"); }
        set currentTime(value) { changeAnimation(this, "seek", number(value)); }
        get playState() { return animationProperty(this, "playState"); }
        get replaceState() { return animationProperty(this, "replaceState"); }
        persist() { changeAnimation(this, "persist"); }
        get playbackRate() { return animationProperty(this, "playbackRate"); }
        set playbackRate(value) { changeAnimation(this, "updatePlaybackRate", number(value)); }
        updatePlaybackRate(value) { this.playbackRate = value; }
        get effect() {
            const animation = this;
            const id = identity(animation, animationIds);
            let effect = animationEffects.get(animation);
            if (effect === undefined) {
                effect = {
                    get target() {
                        const detached = detachedAuthoredEffects.get(effect);
                        return detached === undefined ? wrapNode(animationProperty(animation, "element")) : detached.target;
                    },
                    set target(target) {
                        const detached = detachedAuthoredEffects.get(effect);
                        if (detached !== undefined) {
                            if (target !== null) identity(target, nodeIds);
                            detached.target = target;
                            return;
                        }
                        const result = native("animationRetarget", id,
                            target === null ? null : identity(target, nodeIds));
                        if (result === "TypeError") throw new TypeError("Invalid animation target");
                        if (result !== null) throw new DOMException("Cannot set the effect target", result);
                    },
                    get pseudoElement() {
                        const detached = detachedAuthoredEffects.get(effect);
                        return detached === undefined ? animationProperty(animation, "pseudoElement") : detached.pseudoElement;
                    },
                    getKeyframes() {
                        const detached = detachedAuthoredEffects.get(effect);
                        return parseJson(detached === undefined ? animationProperty(animation, "keyframes") : detached.frames);
                    },
                    getTiming() {
                        const detached = detachedAuthoredEffects.get(effect);
                        return detached === undefined ? timingDictionary(native("animationTiming", id)) : { ...detached.timing };
                    },
                    updateTiming(timing) {
                        if (this !== effect) throw new TypeError("Illegal invocation");
                        const duration = optionalEffectDuration(timing);
                        if (duration === undefined) return;
                        const detached = detachedAuthoredEffects.get(effect);
                        if (detached === undefined) updateEffectDuration(animation, duration);
                        else {
                            if (!Number.isFinite(duration)) throw new DOMException("Unsupported duration", "NotSupportedError");
                            detached.timing.duration = duration;
                        }
                    },
                };
                Object.setPrototypeOf(effect, KeyframeEffect.prototype);
                animationEffects.set(animation, effect);
            }
            return effect;
        }
        set effect(effect) {
            const id = identity(this, animationIds);
            const previous = this.effect;
            if (effect === previous) return;
            const keyframeId = effect === null ? null : identity(effect, keyframeEffectIds);
            const snapshot = previous !== null && !keyframeEffectIds.has(previous) ? {
                target: previous.target, pseudoElement: previous.pseudoElement,
                frames: stringifyJson(previous.getKeyframes()), timing: previous.getTiming(),
            } : null;
            const wasFinished = this.playState === "finished";
            const result = native("animationSetEffect", id, keyframeId);
            if (typeof result === "string") throwEffectError(result);
            if (snapshot !== null) detachedAuthoredEffects.set(previous, snapshot);
            if (result !== null) animationEffects.set(wrapAnimation(result), null);
            animationEffects.set(this, effect);
            if (wasFinished && this.playState !== "finished" && finishedPromises.get(id)?.fulfilled) {
                finishedPromises.delete(id);
            }
        }
        get ready() { return identity(this, readyPromises); }
        get finished() {
            const id = identity(this, animationIds);
            if (!finishedPromises.has(id)) {
                const pending = withResolvers();
                finishedPromises.set(id, pending);
                if (this.playState === "finished") {
                    pending.fulfilled = true;
                    pending.resolve(this);
                } else native("animationWatch", id);
            }
            return finishedPromises.get(id).promise;
        }
        cancel() {
            const id = identity(this, animationIds);
            if (this.playState === "idle") return;
            changeAnimation(this, "cancel");
            const pending = finishedPromises.get(id);
            if (pending !== undefined) {
                pending.promise.catch(() => {});
                pending.reject(new DOMException("The animation was canceled", "AbortError"));
                finishedPromises.delete(id);
            }
            readyPromises.set(this, resolvePromise(this));
        }
        finish() { changeAnimation(this, "finish"); }
        play() {
            const id = identity(this, animationIds);
            if (this.playState === "finished") {
                changeAnimation(this, "play");
                finishedPromises.delete(id);
                return;
            }
            changeAnimation(this, "play");
        }
        pause() { changeAnimation(this, "pause"); }
    }

    class CSSAnimation extends Animation {
        get animationName() { return animationProperty(this, "name"); }
    }

    class CSSTransition extends Animation {
        get transitionProperty() { return animationProperty(this, "name"); }
    }

    function wrapAnimation(id) {
        if (id === null) return null;
        if (!animations.has(id)) {
            const name = native("animationGet", id, "interface");
            const constructor = name === "CSSTransition" ? CSSTransition :
                name === "CSSAnimation" ? CSSAnimation : Animation;
            animations.set(id, new constructor(animationToken, id));
        }
        return animations.get(id);
    }

    function animationsFor(target, options) {
        return native("getAnimations", target, Boolean(options?.subtree)).map(wrapAnimation);
    }

    function isAnimationEvent(type) {
        return /^(animation|transition)(start|iteration|end|cancel|run)$/.test(type);
    }

    function isSvgTimingEvent(type) {
        return type === "beginEvent" || type === "repeatEvent" || type === "endEvent";
    }

    function changesAnimationInterest(type) {
        return isAnimationEvent(type) || isSvgTimingEvent(type);
    }

    function updateAnimationObservers() {
        let css = false;
        const svg = [];
        for (const entry of listeners) {
            if (entry.removed) continue;
            if (isAnimationEvent(entry.type)) css = true;
            if (!isSvgTimingEvent(entry.type)) continue;
            const target = entry.target === window ? 4294967295 :
                entry.target === document ? documentId() : nodeIds.get(entry.target);
            if (target !== undefined) svg.push([target, entry.type, entry.capture]);
        }
        native("animationObservers", css, svg.length ? stringifyJson(svg) : null);
    }
    function listenerCapture(options) {
        return typeof options === "boolean" ? options : Boolean(options && options.capture);
    }

    function addListener(target, type, callback, options) {
        requireWritableSvgUseNode(target);
        type = domString(type);
        if (callback === null || callback === undefined) return;
        const capture = listenerCapture(options);
        if (listeners.some(value =>
            !value.removed && value.target === target && value.type === type &&
            value.callback === callback && value.capture === capture)) return;
        listeners.push({
            target, type, callback, capture, removed: false, once: Boolean(options && options.once),
            passive: Boolean(options && options.passive)
        });
        if (changesAnimationInterest(type)) updateAnimationObservers();
        if (broadcastChannelStates.has(target)) refreshBroadcastReceiver(target);
    }
    function removeListener(target, type, callback, options) {
        requireWritableSvgUseNode(target);
        type = domString(type);
        const capture = listenerCapture(options);
        for (const entry of listeners) {
            if (entry.target === target && entry.type === type &&
                entry.callback === callback && entry.capture === capture) entry.removed = true;
        }
        if (changesAnimationInterest(type)) updateAnimationObservers();
        if (broadcastChannelStates.has(target)) refreshBroadcastReceiver(target);
    }

    function invokeListener(callback, target, event) {
        if (typeof callback === "function") return apply(callback, target, [event]);
        if (callback && typeof callback.handleEvent === "function") callback.handleEvent(event);
    }

    function dispatch(type, target, event = new Event(type), ancestors = [], svgRoute = null, legacyTarget = null) {
        const state = identity(event, eventStates);
        const path = [target, ...ancestors];
        state.target = legacyTarget ?? target;
        state.path = path;
        let failed = false;
        let firstError;
        const snapshot = listeners.slice();
        let observersChanged = false;

        function call(callback, current) {
            try {
                return invokeListener(callback, current, event);
            } catch (error) {
                if (!failed) {
                    failed = true;
                    firstError = error;
                }
            }
        }
        function invoke(current, phase, capture) {
            const route = svgRoute?.get(current);
            const listenerTarget = route ? route.source : current;
            if (route) {
                state.target = route.target;
                state.path = path.slice(route.hidden);
                state.relatedTarget = route.related;
                if (current === route.target) phase = 2;
            }
            state.currentTarget = current;
            state.eventPhase = phase;
            if (!capture && listenerTarget !== null) {
                let handler = listenerTarget["on" + type];
                if (handler === undefined && typeof current.getAttribute === "function") {
                    const attribute = type === "beginEvent" ? "onbegin" : type === "endEvent" ? "onend" :
                        type === "repeatEvent" ? "onrepeat" : "on" + type;
                    const source = current.getAttribute(attribute);
                    if (source !== null) {
                        try { handler = Function("event", source); }
                        catch (error) {
                            if (!failed) { failed = true; firstError = error; }
                        }
                    }
                }
                if (typeof handler === "function" && call(handler, current) === false
                    && type === "click" && state.cancelable) state.defaultPrevented = true;
            }
            for (const entry of snapshot) {
                if (state.immediate) break;
                if (entry.removed || entry.target !== listenerTarget || entry.type !== type || entry.capture !== capture) continue;
                if (entry.once) {
                    if (listenerTarget === current) {
                        entry.removed = true;
                        observersChanged ||= changesAnimationInterest(type);
                    } else {
                        if (entry.calledInstances === undefined) entry.calledInstances = new WeakSet();
                        if (entry.calledInstances.has(current)) continue;
                        entry.calledInstances.add(current);
                    }
                }
                state.passive = entry.passive;
                call(entry.callback, current);
                state.passive = false;
            }
        }
        for (let index = ancestors.length - 1; index >= 0 && !state.stopped; index--) {
            invoke(ancestors[index], 1, true);
        }
        if (!state.stopped) {
            invoke(target, 2, true);
            if (!state.immediate) invoke(target, 2, false);
        }
        if (state.bubbles || svgRoute !== null) {
            for (const ancestor of ancestors) {
                if (state.stopped) break;
                if (state.bubbles || svgRoute.get(ancestor)?.target === ancestor) invoke(ancestor, 3, false);
            }
        }
        if (svgRoute !== null) {
            const outer = svgRoute.get(path[path.length - 1]);
            state.target = outer.target;
            state.relatedTarget = outer.related;
        }
        state.currentTarget = null;
        state.eventPhase = 0;
        state.path = [];
        if (observersChanged) updateAnimationObservers();
        if (failed) throw firstError;
    }

    function eventTarget(id) {
        if (id === 4294967295) return window;
        if (id === 4294967294) return document;
        return mediaQueries.get(id) ?? wrapNode(id);
    }

    class KeyboardEvent extends Event {
        constructor(type, options = {}) {
            super(type, options);
            const fields = {
                key: domString(options.key ?? ""), code: domString(options.code ?? ""),
                location: number(options.location ?? 0), repeat: Boolean(options.repeat),
                isComposing: Boolean(options.isComposing), keyCode: number(options.keyCode ?? 0),
                ctrlKey: Boolean(options.ctrlKey), shiftKey: Boolean(options.shiftKey),
                altKey: Boolean(options.altKey), metaKey: Boolean(options.metaKey),
            };
            for (const [name, value] of Object.entries(fields)) {
                Object.defineProperty(this, name, { value, configurable: true });
            }
        }
        get which() { return this.keyCode; }
        get charCode() { return 0; }
        getModifierState(key) {
            return key === "Control" ? this.ctrlKey : key === "Shift" ? this.shiftKey :
                key === "Alt" ? this.altKey : key === "Meta" && this.metaKey;
        }
    }

    const touchListStates = new WeakMap();
    const touchListToken = {};

    class Touch {
        constructor(init) {
            if (!init || init.identifier === undefined || !("target" in init)
                || !(init.target instanceof EventTarget) && init.target !== window) {
                throw new TypeError("Expected a touch identifier and event target");
            }
            const values = {
                identifier: init.identifier | 0,
                target: init.target,
                screenX: number(init.screenX ?? 0), screenY: number(init.screenY ?? 0),
                clientX: number(init.clientX ?? 0), clientY: number(init.clientY ?? 0),
                pageX: number(init.pageX ?? 0), pageY: number(init.pageY ?? 0),
                radiusX: number(init.radiusX ?? 0), radiusY: number(init.radiusY ?? 0),
                rotationAngle: number(init.rotationAngle ?? 0), force: number(init.force ?? 0),
            };
            for (const [name, value] of Object.entries(values)) {
                Object.defineProperty(this, name, { value, configurable: true });
            }
        }
    }

    class TouchList {
        constructor(token, values) {
            if (token !== touchListToken) throw new TypeError("Illegal constructor");
            const items = [...values];
            for (const [index, touch] of items.entries()) {
                if (!(touch instanceof Touch)) throw new TypeError("Expected a Touch");
                Object.defineProperty(this, index, { value: touch, enumerable: true });
            }
            touchListStates.set(this, items);
        }
        get length() { return identity(this, touchListStates).length; }
        item(index) { return identity(this, touchListStates)[index >>> 0] ?? null; }
    }

    class TouchEvent extends Event {
        constructor(type, options = {}) {
            super(type, options);
            for (const name of ["touches", "targetTouches", "changedTouches"]) {
                const list = new TouchList(touchListToken, options[name] ?? []);
                Object.defineProperty(this, name, { value: list, configurable: true });
            }
            for (const name of ["altKey", "metaKey", "ctrlKey", "shiftKey"]) {
                Object.defineProperty(this, name, { value: Boolean(options[name]), configurable: true });
            }
        }
    }

    for (const iface of [Touch, TouchList, TouchEvent]) {
        Object.defineProperty(iface.prototype, Symbol.toStringTag, {value: iface.name, configurable: true});
    }

    function nativeTouchEvent(type, options, record) {
        const contacts = new Map();
        const touch = point => {
            if (!contacts.has(point.identifier)) {
                contacts.set(point.identifier, new Touch({ ...point, target: eventTarget(point.target) }));
            }
            return contacts.get(point.identifier);
        };
        return new TouchEvent(type, {
            ...options,
            touches: record.active.map(touch),
            targetTouches: record.sameTarget.map(touch),
            changedTouches: [touch(record.changed)],
        });
    }

    function iframeEventTargets(event) {
        const targets = new Set([event.target, event.currentTarget, event.relatedTarget, ...event.composedPath()]);
        const result = [];
        for (const target of targets) {
            if (target === window) result.push([target, 4294967295, 0]);
            else if (target === document) result.push([target, 4294967294, 9]);
            else if (nodeIds.has(target)) {
                const id = nodeIds.get(target);
                result.push([target, id, native("nodeType", id)]);
            }
        }
        return result;
    }

    function dispatchNative(record) {
        if (record.kind === "load" && pendingIframeListeners.size) installPendingIframeListeners();
        const target = eventTarget(record.target);
        const options = { ...record, animation: wrapAnimation(record.animation) };
        const event = record.kind.startsWith("animation") ? new AnimationEvent(record.kind, options) :
            record.kind.startsWith("transition") ? new TransitionEvent(record.kind, options) :
            mediaQueries.has(record.target) ? new MediaQueryListEvent(record.kind, options) :
            record.keyboard ? new KeyboardEvent(record.kind, { ...options, ...record.keyboard }) :
            record.touch ? nativeTouchEvent(record.kind, options, record.touch) :
            record.toggle ? new ToggleEvent(record.kind, { ...options, oldState: record.toggle[0], newState: record.toggle[1] }) :
            new Event(record.kind, options);
        const state = identity(event, eventStates);
        state.isTrusted = true;
        state.timeStamp = record.timeStamp;
        if (record.pointerId !== undefined || /^(?:mouse|pointer)|^(?:click|auxclick|dblclick)$/.test(record.kind)) {
            const values = {
                clientX: record.clientX, clientY: record.clientY,
                x: record.clientX, y: record.clientY,
                button: record.button, buttons: record.buttons,
                relatedTarget: record.relatedTarget === 0 ? null : eventTarget(record.relatedTarget)
            };
            if (record.pointerId !== undefined) {
                values.pointerId = record.pointerId;
                values.pointerType = record.pointerType;
            }
            for (const [name, value] of Object.entries(values)) {
                if (name === "relatedTarget" && record.svgUseRoute) {
                    Object.defineProperty(event, name, { get: () => state.relatedTarget ?? null, configurable: true });
                } else {
                    Object.defineProperty(event, name, { value, configurable: true });
                }
            }
        }
        if (!record.svgUseRoute) {
            try { dispatch(record.kind, target, event, record.path.slice(1).map(eventTarget)); }
            finally { if (record.keyboard) native("testKeyPrevented", event.defaultPrevented); }
            return;
        }
        const route = new Map();
        const path = record.svgUseRoute.map(entry => {
            const current = eventTarget(entry.id);
            const source = entry.source === null ? null : eventTarget(entry.source);
            if (entry.host !== null) svgUseInstances.set(current, {source, host: eventTarget(entry.host)});
            const related = entry.related === 0 ? null : eventTarget(entry.related);
            route.set(current, {source, target: eventTarget(entry.target), hidden: entry.hidden, related});
            return current;
        });
        dispatch(record.kind, path[0], event, path.slice(1), route);
    }

    const domExceptionCodes = {
        IndexSizeError: 1, HierarchyRequestError: 3, WrongDocumentError: 4,
        InvalidCharacterError: 5, NoModificationAllowedError: 7, NotFoundError: 8,
        NotSupportedError: 9, InvalidStateError: 11, SyntaxError: 12,
        InvalidModificationError: 13, NamespaceError: 14, InvalidAccessError: 15,
        SecurityError: 18, NetworkError: 19, AbortError: 20, URLMismatchError: 21,
        QuotaExceededError: 22, TimeoutError: 23, InvalidNodeTypeError: 24, DataCloneError: 25
    };

    class DOMException extends Error {
        constructor(message = "", name = "Error") {
            super(domString(message));
            Object.defineProperty(this, "name", { value: domString(name), configurable: true });
        }
        get code() { return Object.hasOwn(domExceptionCodes, this.name) ? domExceptionCodes[this.name] : 0; }
    }

    for (const name of Object.keys(domExceptionCodes)) {
        const key = name.slice(0, -5).replace(/([a-z])([A-Z])/g, "$1_$2").toUpperCase() + "_ERR";
        Object.defineProperty(DOMException, key, { value: domExceptionCodes[name] });
        Object.defineProperty(DOMException.prototype, key, { value: domExceptionCodes[name] });
    }

    const detachedDocumentToken = {};
    const detachedDocuments = new WeakMap();

    function adoptInto(destination, node, force = false) {
        identity(node, nodeIds);
        if (!force && node.ownerDocument === destination) return node;
        node.remove();
        function reassign(current) {
            if (destination === document) detachedOwners.delete(current);
            else detachedOwners.set(current, destination);
            for (const child of current.childNodes) reassign(child);
        }
        reassign(node);
        return node;
    }

    class XMLDocument extends Document {
        constructor(token, root, mime) {
            super();
            if (token !== detachedDocumentToken) throw new TypeError("Illegal constructor");
            detachedDocuments.set(this, { root, mime });
            if (root !== null) detachedOwners.set(root, this);
        }
        get nodeType() { return 9; }
        get nodeName() { return "#document"; }
        get parentNode() { return null; }
        get ownerDocument() { return null; }
        get childNodes() { return documentChildren(this); }
        get documentElement() { return identity(this, detachedDocuments).root; }
        get contentType() { return identity(this, detachedDocuments).mime; }
        get body() { return this.documentElement?.querySelector("body") ?? null; }
        querySelector(selector) {
            const root = this.documentElement;
            selector = domString(selector);
            if (root === null) {
                querySelectorResult("querySelectorWithin", 0, selector);
                return null;
            }
            const result = root.querySelector(selector);
            if (root.id && selector === "#" + root.id) return root;
            return result;
        }
        getElementById(id) {
            id = domString(id);
            const root = this.documentElement;
            if (root === null) return null;
            if (root.id === id && id !== "") return root;
            return root.querySelectorAll("[id]").find(element => element.id === id) ?? null;
        }
        getElementsByTagName(name) {
            if (arguments.length === 0) throw new TypeError("Expected a qualified name");
            const tag = domString(name);
            if (this === document) {
                const root = documentId();
                return wrapHTMLCollection(() => native("getElementsByTagName", root, tag, false));
            }
            const entry = identity(this, detachedDocuments);
            const htmlNames = entry.mime === "text/html";
            return wrapHTMLCollection(() => entry.root === null ? [] :
                native("getElementsByTagName", identity(entry.root, nodeIds), tag, true, htmlNames));
        }
        getElementsByClassName(names) {
            if (arguments.length === 0) throw new TypeError("Expected a class name");
            const classes = domString(names);
            if (this === document) {
                const root = documentId();
                return wrapHTMLCollection(() => native("getElementsByClassName", root, classes, false));
            }
            const entry = identity(this, detachedDocuments);
            return wrapHTMLCollection(() => entry.root === null ? [] :
                native("getElementsByClassName", identity(entry.root, nodeIds), classes, true, false));
        }
        createElement(name) {
            const element = this.contentType === "text/html" ? document.createElement(name) :
                document.createElementNS(null, name);
            detachedOwners.set(element, this);
            return element;
        }
        createElementNS(namespace, name) {
            const element = document.createElementNS(namespace, name);
            detachedOwners.set(element, this);
            return element;
        }
        adoptNode(node) { return adoptInto(this, node, true); }
    }

    // A script-created Document uses the same detached native nodes as DOMParser.
    for (const name of Object.getOwnPropertyNames(XMLDocument.prototype)) {
        if (name !== "constructor") Object.defineProperty(Document.prototype, name,
            Object.getOwnPropertyDescriptor(XMLDocument.prototype, name));
    }

    const implementation = {
        createDocument(namespace, qualifiedName = "", doctype = null) {
            if (doctype !== null) throw new DOMException("Document type creation is unavailable", "NotSupportedError");
            const name = domString(qualifiedName);
            const root = name === "" ? null : document.createElementNS(namespace, name);
            return new XMLDocument(detachedDocumentToken, root,
                namespace === "http://www.w3.org/2000/svg" ? "image/svg+xml" : "application/xml");
        },
        createHTMLDocument(title) {
            const result = new DOMParser().parseFromString("<!doctype html><html><head></head><body></body></html>", "text/html");
            if (title !== undefined) {
                const element = result.createElement("title");
                element.textContent = domString(title);
                result.documentElement.querySelector("head").appendChild(element);
            }
            return result;
        }
    };

    class DOMParser {
        parseFromString(text, mime) {
            mime = domString(mime);
            if (!["image/svg+xml", "text/html"].includes(mime)) throw new TypeError("Unsupported DOMParser MIME type");
            return new XMLDocument(detachedDocumentToken,
                wrapNode(native("parseDetachedDocument", domString(text), mime)), mime);
        }
    }

    class XMLSerializer {
        serializeToString(node) { return native("xmlSerialize", identity(node, nodeIds)); }
    }

    const sheetIds = new WeakMap();
    const constructedSheets = new Map();
    const adoptedStyleSheetsRecords = new WeakMap();

    function constructedSheetId(sheet) {
        const info = sheetIds.get(sheet);
        if (info === undefined) throw new TypeError("Expected a CSSStyleSheet");
        if (info[1] !== true) throw new DOMException("Expected a constructed stylesheet", "NotAllowedError");
        return info[0];
    }

    function adoptedSheetIndex(key) {
        if (typeof key !== "string" || !key.length) return -1;
        const index = number(key);
        return index >= 0 && index < 4294967295 &&
            Number.isInteger(index) && String(index) === key ? index : -1;
    }

    function defineAdoptedSheetIndex(array, index, value) {
        Object.defineProperty(array, index, { value, writable: true, enumerable: true, configurable: true });
    }

    function adoptedStyleSheetsRecord(owner, root) {
        let record = adoptedStyleSheetsRecords.get(owner);
        if (record !== undefined) return record;
        const target = (root === null ? native("adoptedSheets") : native("shadowAdoptedSheets", root))
            .map(id => constructedSheets.get(id));
        const commit = ids => {
            if (root === null) native("setAdoptedSheets", ...ids);
            else native("setShadowAdoptedSheets", root, ...ids);
        };
        const update = (key, value, receiver) => {
            if (key === "length") {
                const length = +value;
                if (length !== (length >>> 0)) throw new RangeError("Invalid adopted stylesheet list length");
                if (length > target.length) return false;
                if (length !== target.length) {
                    target.length = length;
                    commit(target.map(constructedSheetId));
                }
                return true;
            }
            const index = adoptedSheetIndex(key);
            if (index < 0) return Reflect.set(target, key, value, receiver);
            if (index > target.length) return false;
            const id = constructedSheetId(value);
            if (target[index] === value) return true;
            const ids = target.map(constructedSheetId);
            defineAdoptedSheetIndex(ids, index, id);
            commit(ids);
            defineAdoptedSheetIndex(target, index, value);
            return true;
        };
        const proxy = new Proxy(target, {
            get(_, key, receiver) {
                const index = adoptedSheetIndex(key);
                if (index >= 0) return index < target.length ? target[index] : undefined;
                return Reflect.get(target, key, receiver);
            },
            has(_, key) {
                const index = adoptedSheetIndex(key);
                return index < 0 ? Reflect.has(target, key) : index < target.length;
            },
            set(_, key, value, receiver) { return update(key, value, receiver); },
            defineProperty(_, key, descriptor) {
                const length = key === "length";
                if (!length && adoptedSheetIndex(key) < 0) return Reflect.defineProperty(target, key, descriptor);
                if ("get" in descriptor || "set" in descriptor || descriptor.writable === false) return false;
                if (length && (descriptor.enumerable === true || descriptor.configurable === true)) return false;
                if (!length && (descriptor.enumerable === false || descriptor.configurable === false)) return false;
                return !("value" in descriptor) || update(key, descriptor.value);
            },
            deleteProperty(_, key) {
                if (key === "length") return false;
                const index = adoptedSheetIndex(key);
                if (index < 0) return Reflect.deleteProperty(target, key);
                if (index !== target.length - 1) return false;
                return update("length", index);
            },
            preventExtensions() { return false; },
        });
        record = { target, proxy, commit };
        adoptedStyleSheetsRecords.set(owner, record);
        return record;
    }

    function setAdoptedStyleSheets(owner, root, sheets) {
        const adopted = Array.from(sheets);
        const ids = adopted.map(constructedSheetId);
        const { target, commit } = adoptedStyleSheetsRecord(owner, root);
        commit(ids);
        target.length = 0;
        for (const [index, sheet] of adopted.entries()) defineAdoptedSheetIndex(target, index, sheet);
    }
    const pageSheets = new Map();
    const sheetToken = {};
    const shadowSheetToken = {};
    const shadowSheets = new Map();
    const shadowLists = new WeakMap();
    const styleSheetListRoots = new WeakMap();
    const parseJson = JSON.parse;
    const cssRuleToken = {};
    const ruleEntries = new WeakMap();
    const ownerRuleLists = new WeakMap();
    const ruleListStates = new WeakMap();

    class CSSRule {
        constructor(token) { if (token !== cssRuleToken) throw new TypeError("Illegal constructor"); }
        get cssText() { return ruleText(identity(this, ruleEntries)); }
        get parentRule() {
            const entry = identity(this, ruleEntries);
            return entry.index === null ? null : entry.list.parent;
        }
        get parentStyleSheet() {
            const entry = identity(this, ruleEntries);
            return rulePath(entry) === null ? null : entry.list.sheet;
        }
    }
    Object.defineProperties(CSSRule, {
        PAGE_RULE: { value: 6, enumerable: true },
        MARGIN_RULE: { value: 9, enumerable: true }
    });

    class CSSStyleRule extends CSSRule {}

    function viewTransitionRuleDescriptors(rule) {
        const { viewTransition } = identity(rule, ruleEntries);
        if (viewTransition === null || viewTransition === undefined) throw new TypeError("Illegal invocation");
        return viewTransition;
    }

    class CSSViewTransitionRule extends CSSRule {
        get type() { viewTransitionRuleDescriptors(this); return 0; }
        get navigation() { return viewTransitionRuleDescriptors(this)[0]; }
        get types() { return viewTransitionRuleDescriptors(this)[1]; }
    }

    class CSSGroupingRule extends CSSRule {
        get cssRules() { return ruleList(this, identity(this, ruleEntries).list.sheet); }
        insertRule(rule, index = 0) { return mutateRuleList(this, "sheetInsert", domString(rule), index); }
        deleteRule(index) { mutateRuleList(this, "sheetDelete", undefined, index); }
    }

    class CSSContainerRule extends CSSGroupingRule {}

    class CSSPageRule extends CSSGroupingRule {
        get type() { return CSSRule.PAGE_RULE; }
        get selectorText() { return pageRuleStyle(identity(this, ruleEntries), "selector"); }
        set selectorText(value) { pageRuleStyle(identity(this, ruleEntries), "setSelector", "", domString(value)); }
    }

    class CSSMarginRule extends CSSRule {
        get type() { return CSSRule.MARGIN_RULE; }
        get name() {
            const text = this.cssText;
            return text.slice(1, text.indexOf(" "));
        }
    }

    class CSSRuleList {
        constructor(token) { if (token !== cssRuleToken) throw new TypeError("Illegal constructor"); }
        get length() { return listTexts(identity(this, ruleListStates)).length; }
        item(index) { return ruleAt(identity(this, ruleListStates), number(index) >>> 0) ?? null; }
        *[Symbol.iterator]() {
            for (let index = 0; index < this.length; index++) yield this[index];
        }
    }

    function pageSheet(slot) {
        if (!pageSheets.has(slot)) {
            native("retainAuthorSheet", slot);
            pageSheets.set(slot, new CSSStyleSheet(sheetToken, slot));
        }
        return pageSheets.get(slot);
    }

    function shadowSheet(owner) {
        if (!shadowSheets.has(owner)) shadowSheets.set(owner, new CSSStyleSheet(shadowSheetToken, owner));
        return shadowSheets.get(owner);
    }

    function styleSheetOwners(list) {
        return native("shadowStyleSheets", identity(list, styleSheetListRoots));
    }

    class StyleSheetList {
        constructor() { throw new TypeError("Illegal constructor"); }
        get length() { return styleSheetOwners(this).length; }
        item(index) {
            const owner = styleSheetOwners(this)[number(index) >>> 0];
            return owner === undefined ? null : shadowSheet(owner);
        }
        [Symbol.iterator]() { return styleSheetOwners(this).map(shadowSheet)[Symbol.iterator](); }
    }
    Object.defineProperty(StyleSheetList.prototype, Symbol.toStringTag, {value: "StyleSheetList", configurable: true});

    function shadowStyleSheets(root) {
        if (!shadowLists.has(root)) {
            const id = identity(root, nodeIds);
            const list = new Proxy(create(StyleSheetList.prototype), {
                get(target, key, receiver) {
                    const index = ruleIndex(key);
                    if (index === null) return get(target, key, receiver);
                    const owner = native("shadowStyleSheets", id)[index];
                    return owner === undefined ? undefined : shadowSheet(owner);
                },
                has(target, key) {
                    const index = ruleIndex(key);
                    return index === null ? has(target, key) : index < native("shadowStyleSheets", id).length;
                }
            });
            styleSheetListRoots.set(list, id);
            shadowLists.set(root, list);
        }
        return shadowLists.get(root);
    }

    function rulePath(entry) {
        if (entry.index === null) return null;
        const path = listPath(entry.list);
        return path === null ? null : [...path, entry.index];
    }

    function listPath(list) {
        return list.parent === null ? [] : rulePath(identity(list.parent, ruleEntries));
    }

    function listTexts(list) {
        const path = listPath(list);
        if (path === null) return [];
        return native("sheetRules", ...identity(list.sheet, sheetIds), ...path) ?? [];
    }

    function ruleText(entry) {
        if (entry.index !== null) entry.text = listTexts(entry.list)[entry.index] ?? entry.text;
        return entry.text;
    }

    function ruleIndex(name) {
        return typeof name === "string" && /^(0|[1-9][0-9]*)$/.test(name) ? number(name) : null;
    }

    function ruleList(owner, sheet) {
        let list = ownerRuleLists.get(owner);
        if (list !== undefined) return list.wrapper;
        list = { sheet, parent: owner === sheet ? null : owner, entries: [] };
        const wrapper = new Proxy(new CSSRuleList(cssRuleToken), {
            get(target, name, receiver) {
                const index = ruleIndex(name);
                return index === null ? get(target, name, receiver) : ruleAt(list, index);
            },
            has(target, name) {
                const index = ruleIndex(name);
                return index === null ? has(target, name) : index < listTexts(list).length;
            }
        });
        list.wrapper = wrapper;
        ownerRuleLists.set(owner, list);
        ruleListStates.set(wrapper, list);
        return wrapper;
    }

    function pageRuleStyle(entry, action, name = "", value = "", priority = "") {
        const path = rulePath(entry);
        if (path === null) return action === "length" ? 0 : "";
        const result = native("pageRuleStyle", ...identity(entry.list.sheet, sheetIds),
            entry.margin, action, name, value, priority, ...path);
        return result ?? (action === "length" ? 0 : "");
    }

    function ordinaryRuleStyle(entry, action, name = "", value = "", priority = "") {
        const path = rulePath(entry);
        if (action === "length") return 0;
        if (action === "item") return "";
        if (action === "text") {
            const text = ruleText(entry);
            return text.slice(text.indexOf("{") + 1, text.lastIndexOf("}")).trim();
        }
        if (path === null) return "";
        if (action === "setText") throw new DOMException("Rule declaration replacement is unavailable", "NotSupportedError");
        const operations = { get: "ruleStyleGet", set: "ruleStyleSet", remove: "ruleStyleRemove", priority: "ruleStylePriority" };
        return native(operations[action], identity(entry.list.sheet, sheetIds)[0], name, value, priority, ...path);
    }

    function ruleAt(list, index) {
        const text = listTexts(list)[index];
        if (text === undefined) return undefined;
        const cached = list.entries[index];
        if (cached !== undefined) {
            cached.text = text;
            return cached.rule;
        }
        const [id, constructed] = identity(list.sheet, sheetIds);
        const entry = { list, index, text, margin: list.parent instanceof CSSPageRule };
        const page = text.startsWith("@page ");
        const path = rulePath(entry);
        const viewTransition = text.startsWith("@view-transition ")
            ? native("sheetViewTransition", id, constructed, ...path) : null;
        if (viewTransition !== null) entry.viewTransition = [viewTransition[0], Object.freeze(viewTransition[1])];
        const details = page || entry.margin || viewTransition !== null
            ? null : native("sheetGroup", id, constructed, ...path);
        const group = details === null ? null : parseJson(details);
        const style = group === null && !text.startsWith("@");
        const constructor = page ? CSSPageRule : entry.margin ? CSSMarginRule :
            viewTransition !== null ? CSSViewTransitionRule : group?.container ? CSSContainerRule :
            group !== null ? CSSGroupingRule : style ? CSSStyleRule : CSSRule;
        const rule = new constructor(cssRuleToken);
        entry.rule = rule;
        ruleEntries.set(rule, entry);
        list.entries[index] = entry;
        if (constructed === "shadow") {
            if (style) Object.defineProperty(rule, "selectorText", {
                get() { return rule.cssText.slice(0, rule.cssText.indexOf("{")).trim(); }
            });
        } else if (page || entry.margin) {
            const declaration = styleDeclaration(id, false, "", (...args) => pageRuleStyle(entry, ...args), rule);
            Object.defineProperty(rule, "style", {
                get() { return declaration; },
                set(value) { declaration.cssText = value; }
            });
        } else if (style && !constructed) {
            Object.defineProperties(rule, {
                style: { value: styleDeclaration(id, false, "", (...args) => ordinaryRuleStyle(entry, ...args), rule) },
                selectorText: { get() { return rule.cssText.slice(0, rule.cssText.indexOf("{")).trim(); } }
            });
        }
        if (group !== null) Object.defineProperty(rule, "conditionText", { value: group.conditionText ?? "" });
        if (group?.container) {
            Object.defineProperties(rule, {
                containerName: { value: group.container[0] },
                containerQuery: { value: group.container[1] },
                conditions: { value: (group.conditions ?? []).map(([name, query]) => ({ name, query })) }
            });
        }
        return rule;
    }

    function mutateRuleList(owner, operation, rule, index) {
        const position = number(index) >>> 0;
        const entry = ruleEntries.get(owner);
        const sheet = entry === undefined ? owner : entry.list.sheet;
        const [id, constructed] = identity(sheet, sheetIds);
        const path = entry === undefined ? [] : rulePath(entry);
        if (constructed === "shadow") throw new DOMException("Shadow sheet rule edits are unavailable", "NotSupportedError");
        if (path === null) throw new DOMException("Rule was detached", "InvalidStateError");
        const list = ownerRuleLists.get(owner);
        const removed = operation === "sheetDelete" ? list?.entries[position] : undefined;
        if (removed !== undefined) ruleText(removed);
        const result = native(operation, id, constructed, position, rule, ...path);
        if (typeof result === "string") {
            const separator = result.indexOf(":");
            throw new DOMException(result, separator === -1 ? result : result.slice(0, separator));
        }
        if (list !== undefined && position < list.entries.length) {
            if (operation === "sheetInsert") {
                list.entries.splice(position, 0, undefined);
            } else {
                list.entries.splice(position, 1);
                if (removed !== undefined) removed.index = null;
            }
            for (let index = position; index < list.entries.length; index++) {
                if (list.entries[index] !== undefined) list.entries[index].index = index;
            }
        }
        return result;
    }

    class CSSStyleSheet {
        constructor(options = {}, pageIndex) {
            const shadow = options === shadowSheetToken;
            const constructed = !shadow && options !== sheetToken;
            const id = constructed ? native("sheetCreate", options?.baseURL == null ? null : domString(options.baseURL)) : pageIndex;
            sheetIds.set(this, [id, shadow ? "shadow" : constructed]);
            if (constructed) constructedSheets.set(id, this);
        }
        get ownerNode() {
            const [id, kind] = identity(this, sheetIds);
            return kind === true ? null : wrapNode(native("sheetOwner", id, kind));
        }
        get cssRules() { identity(this, sheetIds); return ruleList(this, this); }
        get rules() { identity(this, sheetIds); return ruleList(this, this); }
        insertRule(rule, index = 0) { return mutateRuleList(this, "sheetInsert", domString(rule), index); }
        deleteRule(index) { mutateRuleList(this, "sheetDelete", undefined, index); }
        removeRule(index = 0) { mutateRuleList(this, "sheetDelete", undefined, index); }
        replaceSync(text) {
            const [id, constructed] = identity(this, sheetIds);
            if (constructed !== true) throw new DOMException("Only constructed sheets can be replaced", "NotAllowedError");
            text = domString(text);
            const list = ownerRuleLists.get(this);
            if (list !== undefined) {
                for (const entry of list.entries) {
                    if (entry !== undefined) {
                        ruleText(entry);
                        entry.index = null;
                    }
                }
                list.entries.length = 0;
            }
            native("sheetReplace", id, text);
        }
        async replace(text) { this.replaceSync(text); return this; }
    }

    const rangeIds = new WeakMap();
    const ranges = new Map();
    const rangeToken = {};
    const selectionToken = {};
    const selectionReceivers = new WeakSet();

    function boundaryId(node) {
        return node === document ? native("documentNode") : identity(node, nodeIds);
    }

    function boundaryNode(id) {
        return id === native("documentNode") ? document : wrapNode(id);
    }

    function wrapRange(id) {
        if (id === null) return null;
        const wrapper = apply(mapGet, ranges, [id]);
        return wrapper ?? new Range(rangeToken, id);
    }

    function requireNativeSuccess(result, name, method) {
        if (result === false || result === null) throw new DOMException(method + " failed", name);
        return result;
    }

    function rangeCall(range, operation, ...args) {
        return native("selection", operation, identity(range, rangeIds), ...args);
    }

    function setBoundary(range, operation, node, offset) {
        const id = boundaryId(node);
        const name = native("nodeType", id) === 10 ? "InvalidNodeTypeError" : "IndexSizeError";
        requireNativeSuccess(rangeCall(range, operation, id, offset), name, operation);
    }

    function relativeBoundary(range, operation, node) {
        requireNativeSuccess(rangeCall(range, operation, boundaryId(node)), "InvalidNodeTypeError", operation);
    }

    const abstractRangeToken = Symbol();
    const staticRanges = new WeakMap();

    function abstractBoundary(range, key, index) {
        return staticRanges.has(range) ? identity(range, staticRanges)[index] : rangeCall(range, key);
    }

    class AbstractRange {
        constructor(token) {
            if (token !== abstractRangeToken) throw new TypeError("Illegal constructor");
        }
        get startContainer() { return boundaryNode(abstractBoundary(this, "startContainer", 0)); }
        get startOffset() { return abstractBoundary(this, "startOffset", 1); }
        get endContainer() { return boundaryNode(abstractBoundary(this, "endContainer", 2)); }
        get endOffset() { return abstractBoundary(this, "endOffset", 3); }
        get collapsed() {
            if (!staticRanges.has(this)) return rangeCall(this, "collapsed");
            const [start, startOffset, end, endOffset] = identity(this, staticRanges);
            return start === end && startOffset === endOffset;
        }
    }

    class StaticRange extends AbstractRange {
        constructor(init) {
            super(abstractRangeToken);
            if (init == null) throw new TypeError("Missing StaticRangeInit");
            const { endContainer, endOffset, startContainer, startOffset } = init;
            if (startOffset === undefined || endOffset === undefined) {
                throw new TypeError("Missing StaticRange boundary offset");
            }
            const start = boundaryId(startContainer);
            const end = boundaryId(endContainer);
            for (const node of [start, end]) {
                const type = native("nodeType", node);
                if (type === 2 || type === 10) throw new DOMException("Invalid boundary container", "InvalidNodeTypeError");
            }
            staticRanges.set(this, [start, startOffset >>> 0, end, endOffset >>> 0]);
        }
    }

    class Range extends AbstractRange {
        constructor(token, existing) {
            super(abstractRangeToken);
            const id = token === rangeToken ? existing : native("selection", "newRange");
            rangeIds.set(this, id);
            apply(mapSet, ranges, [id, this]);
        }
        get commonAncestorContainer() { return boundaryNode(rangeCall(this, "commonAncestor")); }
        setStart(node, offset) { setBoundary(this, "setStart", node, number(offset) >>> 0); }
        setEnd(node, offset) { setBoundary(this, "setEnd", node, number(offset) >>> 0); }
        setStartBefore(node) { relativeBoundary(this, "setStartBefore", node); }
        setStartAfter(node) { relativeBoundary(this, "setStartAfter", node); }
        setEndBefore(node) { relativeBoundary(this, "setEndBefore", node); }
        setEndAfter(node) { relativeBoundary(this, "setEndAfter", node); }
        selectNode(node) { relativeBoundary(this, "selectNode", node); }
        selectNodeContents(node) { relativeBoundary(this, "selectNodeContents", node); }
        collapse(toStart = false) { rangeCall(this, "collapse", Boolean(toStart)); }
        cloneRange() { return wrapRange(rangeCall(this, "clone")); }
        detach() { identity(this, rangeIds); }
        compareBoundaryPoints(how, range) {
            how = number(how) & 65535;
            if (how > 3) throw new DOMException("Invalid comparison", "NotSupportedError");
            return requireNativeSuccess(rangeCall(this, "compareBoundaryPoints", how, identity(range, rangeIds)),
                "WrongDocumentError", "compareBoundaryPoints");
        }
        comparePoint(node, offset) {
            const id = boundaryId(node);
            offset = number(offset) >>> 0;
            if (offset > native("nodeLength", id)) throw new DOMException("Offset exceeds node length", "IndexSizeError");
            return requireNativeSuccess(rangeCall(this, "comparePoint", id, offset), "WrongDocumentError", "comparePoint");
        }
        isPointInRange(node, offset) { return rangeCall(this, "isPointInRange", boundaryId(node), number(offset) >>> 0); }
        intersectsNode(node) { return rangeCall(this, "intersectsNode", boundaryId(node)); }
        cloneContents() { return wrapNode(rangeCall(this, "cloneContents")); }
        extractContents() { return wrapNode(rangeCall(this, "extractContents")); }
        deleteContents() { rangeCall(this, "deleteContents"); }
        insertNode(node) {
            requireNativeSuccess(rangeCall(this, "insertNode", boundaryId(node)), "HierarchyRequestError", "insertNode");
        }
        surroundContents(node) {
            requireNativeSuccess(rangeCall(this, "surroundContents", boundaryId(node)), "InvalidStateError", "surroundContents");
        }
        toString() { return rangeCall(this, "string"); }
    }

    for (const [index, key] of ["START_TO_START", "START_TO_END", "END_TO_END", "END_TO_START"].entries()) {
        Object.defineProperty(Range, key, { value: index });
        Object.defineProperty(Range.prototype, key, { value: index });
    }

    function selectionCall(selection, operation, ...args) {
        if (!selectionReceivers.has(selection)) throw new TypeError("Illegal invocation");
        return native("selection", operation, ...args);
    }

    class Selection {
        constructor(token) {
            if (token !== selectionToken) throw new TypeError("Illegal constructor");
            selectionReceivers.add(this);
        }
        get anchorNode() { return boundaryNode(selectionCall(this, "anchor")?.[0] ?? null); }
        get anchorOffset() { return selectionCall(this, "anchor")?.[1] ?? 0; }
        get focusNode() { return boundaryNode(selectionCall(this, "focus")?.[0] ?? null); }
        get focusOffset() { return selectionCall(this, "focus")?.[1] ?? 0; }
        get isCollapsed() { return selectionCall(this, "isCollapsed"); }
        get rangeCount() { return selectionCall(this, "rangeCount"); }
        get type() { return selectionCall(this, "type"); }
        get direction() { return selectionCall(this, "direction"); }
        getRangeAt(index) {
            return wrapRange(requireNativeSuccess(selectionCall(this, "getRangeAt", number(index) >>> 0),
                "IndexSizeError", "getRangeAt"));
        }
        addRange(range) { selectionCall(this, "addRange", identity(range, rangeIds)); }
        removeRange(range) {
            requireNativeSuccess(selectionCall(this, "removeRange", identity(range, rangeIds)), "NotFoundError", "removeRange");
        }
        removeAllRanges() { selectionCall(this, "removeAllRanges"); }
        empty() { this.removeAllRanges(); }
        collapse(node, offset = 0) {
            const id = node === null ? 0 : boundaryId(node);
            requireNativeSuccess(selectionCall(this, "collapseSelection", id, number(offset) >>> 0),
                "IndexSizeError", "collapse");
        }
        setPosition(node, offset) { this.collapse(node, offset); }
        collapseToStart() { requireNativeSuccess(selectionCall(this, "collapseToStart"), "InvalidStateError", "collapseToStart"); }
        collapseToEnd() { requireNativeSuccess(selectionCall(this, "collapseToEnd"), "InvalidStateError", "collapseToEnd"); }
        extend(node, offset = 0) {
            if (this.rangeCount === 0) throw new DOMException("Selection is empty", "InvalidStateError");
            requireNativeSuccess(selectionCall(this, "extend", boundaryId(node), number(offset) >>> 0), "IndexSizeError", "extend");
        }
        setBaseAndExtent(anchor, anchorOffset, focus, focusOffset) {
            requireNativeSuccess(selectionCall(this, "setBaseAndExtent",
                boundaryId(anchor), number(anchorOffset) >>> 0, boundaryId(focus), number(focusOffset) >>> 0),
                "IndexSizeError", "setBaseAndExtent");
        }
        selectAllChildren(node) {
            requireNativeSuccess(selectionCall(this, "selectAllChildren", boundaryId(node)),
                "InvalidNodeTypeError", "selectAllChildren");
        }
        deleteFromDocument() { selectionCall(this, "deleteFromDocument"); }
        containsNode(node, allowPartial = false) {
            return node != null && selectionCall(this, "containsNode", boundaryId(node), Boolean(allowPartial));
        }
        toString() { return selectionCall(this, "selectionString"); }
    }

    const documentSelection = new Selection(selectionToken);

    const document = {
        __proto__: Document.prototype,
        get nodeType() { return 9; },
        get nodeName() { return "#document"; },
        get ownerDocument() { return null; },
        get parentNode() { return null; },
        get childNodes() { return documentChildren(this); },
        get activeViewTransition() {
            if (this !== document) throw new TypeError("Illegal invocation");
            return activeViewTransition(null);
        },
        startViewTransition(options) {
            if (this !== document) throw new TypeError("Illegal invocation");
            return startViewTransition(null, options);
        },
        createRange() { return new Range(); },
        getSelection() { return documentSelection; },
        createComment(text) { return wrapNode(native("createComment", domString(text))); },
        get documentElement() { return wrapNode(native("documentElement")); },
        get activeElement() { return wrapNode(native("activeElement")) ?? this.body ?? this.documentElement; },
        get scrollingElement() { return wrapNode(native("scrollingElement")); },
        elementFromPoint(x, y) { return wrapNode(native("hitTest", number(x), number(y))); },
        get implementation() { return implementation; },
        adoptNode(node) { return adoptInto(document, node, true); },
        createDocumentFragment() { return wrapNode(native("createFragment")); },
        get head() { return wrapNode(native("head")); },
        get styleSheets() {
            const sheets = native("pageSheets").map(pageSheet);
            sheets.item = index => sheets[number(index) >>> 0] ?? null;
            return sheets;
        },
        get adoptedStyleSheets() {
            if (this !== document) throw new TypeError("Illegal invocation");
            return adoptedStyleSheetsRecord(this, null).proxy;
        },
        set adoptedStyleSheets(sheets) {
            if (this !== document) throw new TypeError("Illegal invocation");
            setAdoptedStyleSheets(this, null, sheets);
        },
        getAnimations() { return animationsFor(null); },
        querySelectorAll(selector) { return querySelectorResult("querySelectorAll", domString(selector)).map(wrapNode); },
        createTextNode(text) { return wrapNode(native("createTextNode", domString(text))); },
        createElementNS(namespace, name) {
            return wrapNode(native("createElementNS", namespace == null ? "" : domString(namespace), domString(name)));
        },
        get body() { return wrapNode(native("body")); },
        get readyState() { return readiness; },
        getElementById(id) {
            if (this !== document || arguments.length === 0) throw new TypeError("Illegal invocation");
            return wrapNode(native("getElementById", domString(id)));
        },
        querySelector(selector) {
            if (this !== document || arguments.length === 0) throw new TypeError("Illegal invocation");
            return wrapNode(querySelectorResult("querySelector", domString(selector)));
        },
        createElement(name) {
            if (this !== document || arguments.length === 0) throw new TypeError("Illegal invocation");
            return wrapNode(native("createElement", domString(name)));
        },
        addEventListener(type, callback, options) { addListener(document, type, callback, options); },
        removeEventListener(type, callback, options) { removeListener(document, type, callback, options); }
    };

    function setTimeout(callback, delay = 0, ...arguments_) {
        let handler = callback;
        if (typeof handler !== "function") {
            const source = domString(handler);
            handler = () => indirectEval(source);
        }
        return native("setTimeout", handler, Math.max(0, number(delay) | 0), ...arguments_);
    }

    function clearTimeout(id) {
        native("clearTimeout", number(id) | 0);
    }

    function requestAnimationFrame(callback) {
        if (typeof callback !== "function") throw new TypeError("Expected an animation frame callback");
        return native("requestAnimationFrame", callback);
    }

    function cancelAnimationFrame(id) {
        native("cancelAnimationFrame", number(id) >>> 0);
    }

    function getComputedStyle(element, pseudo) {
        return styleDeclaration(identity(element, nodeIds), true, pseudo == null ? "" : domString(pseudo));
    }

    const blobText = new WeakMap();
    const objectUrls = new Map();
    let nextObjectUrl = 0;

    class Blob {
        constructor(parts = [], options = {}) {
            const text = Array.from(parts, part => blobText.get(part) ?? domString(part).toWellFormed()).join("");
            blobText.set(this, text);
            const type = domString(options?.type ?? "");
            Object.defineProperty(this, "type", { value: /^[\x20-\x7e]*$/.test(type) ? type.toLowerCase() : "" });
        }
        get size() { return unescape(encodeURIComponent(identity(this, blobText))).length; }
        async text() { return identity(this, blobText); }
    }

    const urlParamStates = new WeakMap();
    const urlParamObjects = new WeakMap();
    const toUSVString = value => domString(value).toWellFormed();

    function paramsFromSearch(search) {
        return native("parseURLSearchParams", search.startsWith("?") ? search.slice(1) : search);
    }

    function paramsInit(init) {
        if ((typeof init !== "object" && typeof init !== "function") || init === null) {
            return paramsFromSearch(toUSVString(init));
        }
        const iterate = init[Symbol.iterator];
        if (iterate != null) {
            return Array.from({ [Symbol.iterator]: () => apply(iterate, init, []) }, entry => {
                if (entry === null || (typeof entry !== "object" && typeof entry !== "function")) {
                    throw new TypeError("Expected an iterable name/value pair");
                }
                const iter = entry[Symbol.iterator];
                const pair = Array.from({ [Symbol.iterator]: () => apply(iter, entry, []) }, toUSVString);
                if (pair.length !== 2) throw new TypeError("Expected a name/value pair");
                return pair;
            });
        }
        const record = new Map();
        for (const name of Reflect.ownKeys(init)) {
            if (Object.prototype.propertyIsEnumerable.call(init, name)) {
                record.set(toUSVString(name), toUSVString(init[name]));
            }
        }
        return Array.from(record);
    }

    function serializedParams(state) {
        return native("serializeURLSearchParams", stringifyJson(state.pairs));
    }

    function updateParams(state) {
        if (state.url !== null) setURLSearch(state.url, serializedParams(state), false);
    }

    function paramState(receiver, argc, minimum) {
        const state = identity(receiver, urlParamStates);
        if (argc < minimum) throw new TypeError("Missing URLSearchParams argument");
        return state;
    }

    function* paramIterator(state, select) {
        for (let i = 0; i < state.pairs.length; i++) yield select(state.pairs[i]);
    }

    class URLSearchParams {
        constructor(init = "") { urlParamStates.set(this, { pairs: paramsInit(init), url: null }); }
        get size() { return identity(this, urlParamStates).pairs.length; }
        append(name, value) {
            const state = paramState(this, arguments.length, 2);
            const pair = [toUSVString(name), toUSVString(value)];
            state.pairs.push(pair);
            updateParams(state);
        }
        delete(name, value = undefined) {
            const state = paramState(this, arguments.length, 1);
            name = toUSVString(name);
            if (value !== undefined) value = toUSVString(value);
            state.pairs = state.pairs.filter(pair => pair[0] !== name || (value !== undefined && pair[1] !== value));
            updateParams(state);
        }
        get(name) {
            const state = paramState(this, arguments.length, 1);
            name = toUSVString(name);
            return state.pairs.find(pair => pair[0] === name)?.[1] ?? null;
        }
        getAll(name) {
            const state = paramState(this, arguments.length, 1);
            name = toUSVString(name);
            return state.pairs.filter(pair => pair[0] === name).map(pair => pair[1]);
        }
        has(name, value = undefined) {
            const state = paramState(this, arguments.length, 1);
            name = toUSVString(name);
            if (value !== undefined) value = toUSVString(value);
            return state.pairs.some(pair => pair[0] === name && (value === undefined || pair[1] === value));
        }
        set(name, value) {
            const state = paramState(this, arguments.length, 2);
            const pair = [toUSVString(name), toUSVString(value)];
            const first = state.pairs.findIndex(entry => entry[0] === pair[0]);
            if (first < 0) state.pairs.push(pair);
            else {
                state.pairs[first] = pair;
                state.pairs = state.pairs.filter((entry, index) => index === first || entry[0] !== pair[0]);
            }
            updateParams(state);
        }
        sort() {
            const state = identity(this, urlParamStates);
            state.pairs.sort(([a], [b]) => a < b ? -1 : a > b ? 1 : 0);
            updateParams(state);
        }
        entries() { return paramIterator(identity(this, urlParamStates), pair => [...pair]); }
        keys() { return paramIterator(identity(this, urlParamStates), pair => pair[0]); }
        values() { return paramIterator(identity(this, urlParamStates), pair => pair[1]); }
        forEach(callback, thisArg = undefined) {
            const state = paramState(this, arguments.length, 1);
            if (typeof callback !== "function") throw new TypeError("Expected a callback");
            for (let i = 0; i < state.pairs.length; i++) {
                const [name, value] = state.pairs[i];
                apply(callback, thisArg, [value, name, this]);
            }
        }
        toString() { return serializedParams(identity(this, urlParamStates)); }
    }

    Object.defineProperty(URLSearchParams.prototype, Symbol.iterator, {
        value: URLSearchParams.prototype.entries, writable: true, configurable: true
    });

    const parsedUrls = new WeakMap();
    function parseUrl(input, base) {
        const parsed = native("parseURL", domString(input).toWellFormed(),
            base === undefined ? null : domString(base).toWellFormed());
        if (parsed === null) throw new TypeError("Invalid URL");
        return parseJson(parsed);
    }

    function setURLRecord(receiver, record, refreshParams) {
        parsedUrls.set(receiver, record);
        const params = urlParamObjects.get(receiver);
        if (refreshParams && params !== undefined) {
            identity(params, urlParamStates).pairs = paramsFromSearch(record.search);
        }
    }

    function setURLSearch(receiver, value, refreshParams) {
        const current = identity(receiver, parsedUrls);
        const parsed = native("setURLSearch", current.href, toUSVString(value));
        setURLRecord(receiver, parseJson(parsed), refreshParams);
    }

    class URL {
        constructor(input, base) { parsedUrls.set(this, parseUrl(input, base)); }
        static createObjectURL(blob) {
            const source = identity(blob, blobText);
            const url = "blob:webcore/" + ++nextObjectUrl;
            objectUrls.set(url, source);
            return url;
        }
        static revokeObjectURL(url) { objectUrls.delete(domString(url)); }
        get href() { return identity(this, parsedUrls).href; }
        set href(value) {
            identity(this, parsedUrls);
            setURLRecord(this, parseUrl(value), true);
        }
        get search() { return identity(this, parsedUrls).search; }
        set search(value) { setURLSearch(this, value, true); }
        get searchParams() {
            const url = identity(this, parsedUrls);
            let params = urlParamObjects.get(this);
            if (params === undefined) {
                params = new URLSearchParams(url.search);
                identity(params, urlParamStates).url = this;
                urlParamObjects.set(this, params);
            }
            return params;
        }
        toString() { return this.href; }
        toJSON() { return this.href; }
    }

    for (const name of ["origin", "protocol", "username", "password", "host", "hostname",
        "port", "pathname", "hash"]) {
        Object.defineProperty(URL.prototype, name, {
            get() { return identity(this, parsedUrls)[name]; },
            enumerable: true, configurable: true
        });
    }

    Object.defineProperty(URL.prototype, "search", { enumerable: true });

    const paintWorklet = {
        async addModule(url) {
            url = domString(url);
            const error = native("paintAddModule", url, objectUrls.get(url) ?? null);
            if (error !== null) throw new DOMException(error, "AbortError");
        }
    };

    function collectionBuiltins(collection, names) {
        const prototype = collection.prototype;
        const methods = { size: Object.getOwnPropertyDescriptor(prototype, "size").get };
        for (const name of names) methods[name] = prototype[name];
        return methods;
    }

    const HighlightSet = Set;
    const setMethods = collectionBuiltins(Set, ["add", "delete", "clear", "has", "entries", "values", "forEach"]);
    const mapMethods = collectionBuiltins(Map, ["set", "delete", "clear", "has", "get", "entries", "keys", "values", "forEach"]);
    const highlightStates = new WeakMap();
    const highlightEntries = new Map();

    function highlightRange(range) {
        if (rangeIds.has(range) || staticRanges.has(range)) return range;
        throw new TypeError("Expected an AbstractRange");
    }

    function syncHighlight(name, state) {
        const payload = [];
        for (const range of apply(setMethods.values, state.ranges, [])) {
            payload.push(rangeIds.has(range) ? identity(range, rangeIds) : identity(range, staticRanges));
        }
        native("highlightSet", name, state.priority, state.type, payload);
    }

    function refreshHighlight(state) {
        for (const name of apply(setMethods.values, state.names, [])) syncHighlight(name, state);
    }

    class Highlight {
        constructor(...ranges) {
            const state = { ranges: new HighlightSet(), names: new HighlightSet(), priority: 0, type: "highlight" };
            highlightStates.set(this, state);
            for (const range of ranges) apply(setMethods.add, state.ranges, [highlightRange(range)]);
        }
        get priority() { return identity(this, highlightStates).priority; }
        set priority(value) {
            const state = identity(this, highlightStates);
            const priority = +value | 0;
            if (state.priority === priority) return;
            state.priority = priority;
            refreshHighlight(state);
        }
        get type() { return identity(this, highlightStates).type; }
        set type(value) {
            const state = identity(this, highlightStates);
            const type = domString(value);
            if (type !== "highlight" && type !== "spelling-error" && type !== "grammar-error") {
                throw new TypeError("Invalid HighlightType");
            }
            if (state.type === type) return;
            state.type = type;
            refreshHighlight(state);
        }
        get size() { return apply(setMethods.size, identity(this, highlightStates).ranges, []); }
        add(range) {
            const state = identity(this, highlightStates);
            range = highlightRange(range);
            if (!apply(setMethods.has, state.ranges, [range])) {
                apply(setMethods.add, state.ranges, [range]);
                refreshHighlight(state);
            }
            return this;
        }
        delete(range) {
            const state = identity(this, highlightStates);
            if (!apply(setMethods.delete, state.ranges, [highlightRange(range)])) return false;
            refreshHighlight(state);
            return true;
        }
        clear() {
            const state = identity(this, highlightStates);
            if (apply(setMethods.size, state.ranges, []) === 0) return;
            apply(setMethods.clear, state.ranges, []);
            refreshHighlight(state);
        }
        has(range) { return apply(setMethods.has, identity(this, highlightStates).ranges, [highlightRange(range)]); }
        entries() { return apply(setMethods.entries, identity(this, highlightStates).ranges, []); }
        values() { return apply(setMethods.values, identity(this, highlightStates).ranges, []); }
        forEach(callback, receiver) {
            const state = identity(this, highlightStates);
            if (typeof callback !== "function") throw new TypeError("Expected a callback");
            apply(setMethods.forEach, state.ranges, [range => apply(callback, receiver, [range, range, this])]);
        }
    }

    function registryEntries(registry) {
        if (registry !== highlightRegistry) throw new TypeError("Illegal invocation");
        return highlightEntries;
    }

    function highlightName(count, name) {
        if (count === 0) throw new TypeError("Missing highlight name");
        return domString(name);
    }

    class HighlightRegistry {
        constructor() { throw new TypeError("Illegal constructor"); }
        get size() { return apply(mapMethods.size, registryEntries(this), []); }
        get(name) { return apply(mapMethods.get, registryEntries(this), [highlightName(arguments.length, name)]); }
        has(name) { return apply(mapMethods.has, registryEntries(this), [highlightName(arguments.length, name)]); }
        set(name, highlight) {
            const entries = registryEntries(this);
            name = highlightName(arguments.length, name);
            const state = identity(highlight, highlightStates);
            const previous = apply(mapMethods.get, entries, [name]);
            if (previous === highlight) return this;
            if (previous !== undefined) {
                apply(setMethods.delete, identity(previous, highlightStates).names, [name]);
            }
            apply(mapMethods.set, entries, [name, highlight]);
            apply(setMethods.add, state.names, [name]);
            syncHighlight(name, state);
            return this;
        }
        delete(name) {
            const entries = registryEntries(this);
            name = highlightName(arguments.length, name);
            const previous = apply(mapMethods.get, entries, [name]);
            if (previous === undefined) return false;
            apply(setMethods.delete, identity(previous, highlightStates).names, [name]);
            apply(mapMethods.delete, entries, [name]);
            native("highlightDelete", name);
            return true;
        }
        clear() {
            const entries = registryEntries(this);
            if (apply(mapMethods.size, entries, []) === 0) return;
            for (const [name, highlight] of apply(mapMethods.entries, entries, [])) {
                apply(setMethods.delete, identity(highlight, highlightStates).names, [name]);
            }
            apply(mapMethods.clear, entries, []);
            native("highlightClear");
        }
        entries() { return apply(mapMethods.entries, registryEntries(this), []); }
        keys() { return apply(mapMethods.keys, registryEntries(this), []); }
        values() { return apply(mapMethods.values, registryEntries(this), []); }
        forEach(callback, receiver) {
            const entries = registryEntries(this);
            if (typeof callback !== "function") throw new TypeError("Expected a callback");
            apply(mapMethods.forEach, entries, [(highlight, name) => apply(callback, receiver, [highlight, name, this])]);
        }
    }

    for (const type of [AbstractRange, Range, StaticRange, Highlight, HighlightRegistry]) {
        Object.defineProperty(type.prototype, Symbol.toStringTag, { value: type.name, configurable: true });
    }
    Object.defineProperties(Highlight.prototype, {
        keys: { value: Highlight.prototype.values, configurable: true, writable: true },
        [Symbol.iterator]: { value: Highlight.prototype.values, configurable: true, writable: true }
    });
    Object.defineProperty(HighlightRegistry.prototype, Symbol.iterator, {
        value: HighlightRegistry.prototype.entries, configurable: true, writable: true
    });
    const highlightRegistry = create(HighlightRegistry.prototype);

    const CSS = {
        get highlights() { return highlightRegistry; },
        paintWorklet,
        registerProperty(definition) {
            if (definition == null || definition.name === undefined || definition.inherits === undefined) {
                throw new TypeError("A property definition requires name and inherits");
            }
            const value = definition.initialValue;
            const error = native("registerProperty", domString(definition.name), domString(definition.syntax ?? "*"),
                Boolean(definition.inherits), value === undefined ? null : domString(value));
            if (error !== null) {
                throw new DOMException("Invalid custom property registration", error === "unsupported" ? "SyntaxError" : error);
            }
        },
        supports(property, value) {
            return arguments.length > 1 ? native("cssSupports", domString(property), domString(value)) :
                native("cssSupports", domString(property));
        }
    };

    const console = {
        log(...args) { native("console", "log", ...args); },
        info(...args) { native("console", "info", ...args); },
        warn(...args) { native("console", "warn", ...args); },
        error(...args) { native("console", "error", ...args); },
        debug(...args) { native("console", "debug", ...args); }
    };
    const performance = { now() { return native("performanceNow"); } };

    const window = globalThis;
    const windows = new Map();
    const windowIds = new WeakMap();
    let windowContext;

    function currentWindowContext() {
        if (windowContext === undefined) {
            windowContext = native("windowContext");
            windows.set(windowContext[0], window);
            windowIds.set(window, windowContext[0]);
        }
        return windowContext;
    }

    // Encode records into a graph so the receiving realm owns all objects.
    function encodeMessageRecords(data) {
        const seen = new Map();
        const records = [];
        function encode(value) {
            if (value === undefined) return ["undefined"];
            if (typeof value === "bigint") return ["bigint", string(value)];
            if (typeof value === "number" && (!Number.isFinite(value) || Object.is(value, -0))) {
                return ["number", Object.is(value, -0) ? "-0" : string(value)];
            }
            if (typeof value === "function" || typeof value === "symbol") {
                throw new DOMException("The message could not be cloned", "DataCloneError");
            }
            if (value === null || typeof value !== "object") return ["value", value];
            if (!Array.isArray(value)) {
                const prototype = Object.getPrototypeOf(value);
                if (prototype !== Object.prototype && prototype !== null) {
                    throw new DOMException("The message type is unsupported", "DataCloneError");
                }
            }
            if (seen.has(value)) return ["record", seen.get(value)];
            const index = records.length;
            seen.set(value, index);
            const properties = [];
            records.push([Array.isArray(value) ? value.length : null, properties]);
            for (const key of Object.keys(value)) properties.push([key, encode(value[key])]);
            return ["record", index];
        }
        const root = encode(data);
        return stringifyJson([root, records]);
    }

    function decodeMessageRecords(source) {
        const [root, records] = parseJson(source);
        const values = records.map(([length]) => length === null ? {} : new Array(length));
        function decode([kind, value]) {
            switch (kind) {
                case "record": return values[value];
                case "value": return value;
                case "number": return number(value);
                case "bigint": return BigInt(value);
                case "undefined": return undefined;
            }
        }
        records.forEach(([, properties], index) => {
            for (const [key, value] of properties) {
                Object.defineProperty(values[index], key, {
                    value: decode(value), configurable: true, enumerable: true, writable: true
                });
            }
        });
        return decode(root);
    }

    function postMessage(data, targetOrigin, transfer) {
        if (arguments.length === 0) throw new TypeError("Expected a message");
        currentWindowContext();
        const target = identity(this, windowIds);
        if (arguments.length < 3 && (targetOrigin == null ||
            typeof targetOrigin === "object" || typeof targetOrigin === "function")) {
            const options = targetOrigin;
            targetOrigin = options?.targetOrigin;
            if (targetOrigin === undefined) targetOrigin = "/";
            transfer = options?.transfer;
        }
        const origin = domString(targetOrigin).toWellFormed();
        if (transfer !== undefined) {
            for (const item of transfer) {
                throw new DOMException("The transfer list is unsupported", "DataCloneError");
            }
        }
        if (typeof data === "function" || typeof data === "symbol") {
            throw new DOMException("The message could not be cloned", "DataCloneError");
        }
        const encoded = data !== null && typeof data === "object";
        const error = native("postMessage", target, encoded ? encodeMessageRecords(data) : data, origin, encoded);
        if (error !== null) throw new DOMException("Could not post the message", error);
    }

    function refreshBroadcastReceiver(channel) {
        const state = identity(channel, broadcastChannelStates);
        const observing = state.onmessage !== null || state.onmessageerror !== null ||
            listeners.some(entry => entry.target === channel && !entry.removed &&
                (entry.type === "message" || entry.type === "messageerror"));
        if (!state.closed && observing) broadcastReceivers.set(state.id, channel);
        else broadcastReceivers.delete(state.id);
    }

    class BroadcastChannel extends EventTarget {
        constructor(name) {
            if (arguments.length === 0) throw new TypeError("Expected a channel name");
            super();
            name = domString(name);
            const id = native("broadcastOpen", name);
            if (typeof id === "string") throw new DOMException("Could not open the channel", id);
            broadcastChannelStates.set(this, {id, name, closed: false, onmessage: null, onmessageerror: null});
        }
        get name() { return identity(this, broadcastChannelStates).name; }
        get onmessage() { return identity(this, broadcastChannelStates).onmessage; }
        set onmessage(callback) {
            identity(this, broadcastChannelStates).onmessage = typeof callback === "function" ? callback : null;
            refreshBroadcastReceiver(this);
        }
        get onmessageerror() { return identity(this, broadcastChannelStates).onmessageerror; }
        set onmessageerror(callback) {
            identity(this, broadcastChannelStates).onmessageerror = typeof callback === "function" ? callback : null;
            refreshBroadcastReceiver(this);
        }
        postMessage(message) {
            const state = identity(this, broadcastChannelStates);
            if (arguments.length === 0) throw new TypeError("Expected a message");
            if (state.closed) throw new DOMException("Channel is closed", "InvalidStateError");
            const data = encodeMessageRecords(message);
            const error = native("broadcastPost", state.id, data);
            if (error !== null) throw new DOMException("Could not post the message", error);
        }
        close() {
            const state = identity(this, broadcastChannelStates);
            if (state.closed) return;
            state.closed = true;
            broadcastReceivers.delete(state.id);
            native("broadcastClose", state.id);
        }
    }
    Object.defineProperty(BroadcastChannel.prototype, Symbol.toStringTag, {
        value: "BroadcastChannel", configurable: true
    });

    const remoteLocations = new WeakMap();
    const remoteWindowPrototype = {
        get location() {
            const target = identity(this, windowIds);
            let location = remoteLocations.get(this);
            if (location === undefined) {
                location = {
                    reload() {
                        if (this !== location) throw new TypeError("Illegal invocation");
                        const error = native("reloadFrameWindow", target);
                        if (error !== null) throw new DOMException("Could not reload the frame", error);
                    }
                };
                if (target > 0 && target < 0x80000000) {
                    Object.defineProperty(location, "href", {
                        set(value) {
                            if (this !== location) throw new TypeError("Illegal invocation");
                            const error = native("navigateFrameWindow", target, toUSVString(value));
                            if (error !== null) throw new DOMException("Could not navigate the frame", error);
                        },
                        enumerable: true
                    });
                }
                remoteLocations.set(this, location);
            }
            return location;
        },
        get window() { identity(this, windowIds); return this; },
        get self() { identity(this, windowIds); return this; },
        get parent() { identity(this, windowIds); return wrapWindow(0); },
        get top() {
            const target = identity(this, windowIds);
            return wrapWindow(target >= 0x80000000 ? target : 0);
        },
        get closed() { return native("popupClosed", identity(this, windowIds)); },
        close() { native("popupClose", identity(this, windowIds)); },
        postMessage
    };

    function childWindowScrollTo(...args) {
        const error = scroll("frameScrollTo", identity(this, windowIds), args);
        if (typeof error === "string") throw new DOMException("Could not scroll the frame", error);
    }

    const childWindowPrototype = {
        __proto__: remoteWindowPrototype,
        get document() {
            const generation = native("frameWindowDocument", identity(this, windowIds));
            if (typeof generation === "string") throw new DOMException("Could not access the frame", generation);
            return wrapIframeDocument(generation);
        },
        get scrollTo() {
            const error = native("frameScrollAccess", identity(this, windowIds));
            if (error !== null) throw new DOMException("Could not access the frame", error);
            return childWindowScrollTo;
        }
    };

    const frameWindowMethods = new WeakMap();

    function frameWindowGlobal(id, member) {
        const global = native("frameWindowGlobal", id);
        if (typeof global === "string") {
            if (member === "then" && global === "SecurityError") return null;
            throw new DOMException("Could not access the frame", global);
        }
        return global;
    }

    function frameWindowMember(id, name, receiver) {
        const global = frameWindowGlobal(id, name);
        if (global === null) return undefined;
        const value = get(global, name, global);
        if (value === global) return receiver;
        if (typeof value !== "function") return value;
        let methods = frameWindowMethods.get(receiver);
        if (methods === undefined) {
            methods = new WeakMap();
            frameWindowMethods.set(receiver, methods);
        }
        let method = methods.get(value);
        if (method === undefined) {
            method = new Proxy(value, {
                apply(target, self, args) {
                    if (frameWindowGlobal(id) !== global) throw new DOMException("The frame has navigated", "SecurityError");
                    const result = apply(target, self === receiver ? global : self, args);
                    return result === global ? receiver : result;
                },
                construct(target, args, constructor) {
                    if (frameWindowGlobal(id) !== global) throw new DOMException("The frame has navigated", "SecurityError");
                    return Reflect.construct(target, args, constructor === method ? target : constructor);
                }
            });
            methods.set(value, method);
        }
        return method;
    }

    const relatedWindowFunctions = new WeakMap();

    function openerGlobal() {
        const global = native("popupOpenerGlobal");
        if (global === null) throw new DOMException("Could not access the opener", "SecurityError");
        return global;
    }

    function frameParentGlobal(name) {
        const global = native("frameParentGlobal");
        if (global === null && name !== "then") {
            throw new DOMException("Could not access the parent window", "SecurityError");
        }
        return global;
    }

    function relatedWindowMember(globalForWindow, changedMessage, name, receiver) {
        const global = globalForWindow(name);
        if (global === null) return undefined;
        const value = get(global, name, global);
        if (value === global) return receiver;
        if (typeof value !== "function") return value;
        let callback = relatedWindowFunctions.get(value);
        if (callback === undefined) {
            callback = (...args) => {
                if (globalForWindow() !== global) throw new DOMException(changedMessage, "SecurityError");
                const result = apply(value, global, args);
                return result === global ? receiver : result;
            };
            relatedWindowFunctions.set(value, callback);
        }
        return callback;
    }

    function wrapWindow(id) {
        if (id === null) return null;
        const [current, parent, , opener] = currentWindowContext();
        let wrapper = windows.get(id);
        if (wrapper === undefined) {
            const child = id > 0 && id < 0x80000000;
            wrapper = create(child ? childWindowPrototype : remoteWindowPrototype);
            if (child) {
                wrapper = new Proxy(wrapper, {
                    get(target, name, receiver) {
                        if (typeof name !== "string" || has(target, name)) return get(target, name, receiver);
                        return frameWindowMember(id, name, receiver);
                    }
                });
            }
            const parentOfFrame = id === parent && current > 0 && current < 0x80000000;
            if (id === opener || parentOfFrame) wrapper = new Proxy(wrapper, {
                get(target, name, receiver) {
                    if (typeof name !== "string" || has(target, name)) return get(target, name, receiver);
                    return parentOfFrame
                        ? relatedWindowMember(frameParentGlobal, "The parent window has changed", name, receiver)
                        : relatedWindowMember(openerGlobal, "The opener has changed", name, receiver);
                }
            });
            windows.set(id, wrapper);
            windowIds.set(wrapper, id);
        }
        return wrapper;
    }

    const location = { toString() { return native("windowLocationURL"); } };
    Object.defineProperties(location, {
        assign: { value(href) {
            if (this !== location || arguments.length === 0) throw new TypeError("Expected a URL");
            const error = native("windowNavigateLocation", "href", toUSVString(href));
            if (error !== null) throw new DOMException("Could not navigate this window's document", error);
        } },
        replace: { value(href) {
            if (this !== location || arguments.length === 0) throw new TypeError("Expected a URL");
            const error = native("popupReplace", toUSVString(href));
            if (error !== null) throw new DOMException("Could not replace this window's document", error);
        } },
        reload: { value() {
            if (this !== location) throw new TypeError("Illegal invocation");
            const error = native("popupReload");
            if (error !== null) throw new DOMException("Could not reload this window's document", error);
        } }
    });

    function open(url = "", target = "_blank", features = "") {
        target = domString(target);
        if (target !== "" && target.toLowerCase() !== "_blank") {
            throw new DOMException("Named windows are unavailable", "NotSupportedError");
        }
        const noopener = domString(features).toLowerCase().split(/[\s,]+/).some(flag => {
            const [name, value] = flag.split("=");
            return (name === "noopener" || name === "noreferrer") &&
                (value === undefined || value === "" || value === "yes" || value === "true" ||
                    parseInt(value, 10) !== 0 && !Number.isNaN(parseInt(value, 10)));
        });
        const result = native("popupOpen", toUSVString(url), noopener);
        if (typeof result === "string") throw new DOMException("Could not open a window", result);
        return wrapWindow(result);
    }
    for (const name of ["href", "origin", "protocol", "host", "hostname", "port", "pathname", "search", "hash"]) {
        const descriptor = {
            get() { return parseUrl(native("windowLocationURL"))[name]; }, enumerable: true
        };
        if (name === "hash" || name === "href" || name === "search") {
            descriptor.set = value => {
                const error = native("windowNavigateLocation", name, toUSVString(value));
                if (error !== null) throw new DOMException("Could not navigate this window's document", error);
            };
        }
        Object.defineProperty(location, name, descriptor);
    }

    const scrollTo = (...args) => scroll("scrollTo", null, args);
    const scrollBy = (...args) => scroll("scrollBy", null, args);
    Object.defineProperties(window, {
        innerWidth: { get() { return native("viewportWidth"); }, configurable: true },
        innerHeight: { get() { return native("viewportHeight"); }, configurable: true },
        scrollX: { get() { return native("viewportScrollX"); }, configurable: true },
        scrollY: { get() { return native("viewportScrollY"); }, configurable: true },
        pageXOffset: { get() { return native("viewportScrollX"); }, configurable: true },
        pageYOffset: { get() { return native("viewportScrollY"); }, configurable: true },
        scroll: { value: scrollTo, writable: true, configurable: true },
        scrollTo: { value: scrollTo, writable: true, configurable: true },
        scrollBy: { value: scrollBy, writable: true, configurable: true },
        ShadowRoot: { value: ShadowRoot, writable: true, configurable: true },
        NodeList: { value: NodeList, writable: true, configurable: true },
        HTMLCollection: { value: HTMLCollection, writable: true, configurable: true },
        CSSStyleValue: { value: CSSStyleValue, writable: true, configurable: true },
        CSSImageValue: { value: CSSImageValue, writable: true, configurable: true },
        CSSKeywordValue: { value: CSSKeywordValue, writable: true, configurable: true },
        CSSUnitValue: { value: CSSUnitValue, writable: true, configurable: true },
        StylePropertyMapReadOnly: { value: StylePropertyMapReadOnly, writable: true, configurable: true },
        AbstractRange: { value: AbstractRange, writable: true, configurable: true },
        Range: { value: Range, writable: true, configurable: true },
        StaticRange: { value: StaticRange, writable: true, configurable: true },
        Highlight: { value: Highlight, writable: true, configurable: true },
        HighlightRegistry: { value: HighlightRegistry, writable: true, configurable: true },
        Selection: { value: Selection, writable: true, configurable: true },
        getSelection: { value: () => documentSelection, writable: true, configurable: true },
        Event: { value: Event, writable: true, configurable: true },
        MessageEvent: { value: MessageEvent, writable: true, configurable: true },
        MediaQueryList: { value: MediaQueryList, writable: true, configurable: true },
        MediaQueryListEvent: { value: MediaQueryListEvent, writable: true, configurable: true },
        matchMedia: { value: matchMedia, writable: true, configurable: true },
        AnimationEvent: { value: AnimationEvent, writable: true, configurable: true },
        ViewTransition: { value: ViewTransition, writable: true, configurable: true },
        ViewTransitionTypeSet: { value: ViewTransitionTypeSet, writable: true, configurable: true },
        TransitionEvent: { value: TransitionEvent, writable: true, configurable: true },
        ToggleEvent: { value: ToggleEvent, writable: true, configurable: true },
        AnimationTimeline: { value: AnimationTimeline, writable: true, configurable: true },
        DocumentTimeline: { value: DocumentTimeline, writable: true, configurable: true },
        Animation: { value: Animation, writable: true, configurable: true },
        CSSAnimation: { value: CSSAnimation, writable: true, configurable: true },
        KeyframeEffect: { value: KeyframeEffect, writable: true, configurable: true },
        CSSTransition: { value: CSSTransition, writable: true, configurable: true },
        Blob: { value: Blob, writable: true, configurable: true },
        URL: { value: URL, writable: true, configurable: true },
        URLSearchParams: { value: URLSearchParams, writable: true, configurable: true },
        CanvasFilter: { value: CanvasFilter, writable: true, configurable: true },
        DOMException: { value: DOMException, writable: true, configurable: true },
        DOMParser: { value: DOMParser, writable: true, configurable: true },
        EventTarget: { value: EventTarget, writable: true, configurable: true },
        Node: { value: Node, writable: true, configurable: true },
        Element: { value: Element, writable: true, configurable: true },
        HTMLElement: { value: HTMLElement, writable: true, configurable: true },
        MathMLElement: { value: MathMLElement, writable: true, configurable: true },
        DOMStringMap: { value: DOMStringMap, writable: true, configurable: true },
        CustomElementRegistry: { value: CustomElementRegistry, writable: true, configurable: true },
        customElements: { value: customElements, configurable: true },
        SVGElement: { value: SVGElement, writable: true, configurable: true },
        SVGGraphicsElement: { value: SVGGraphicsElement, writable: true, configurable: true },
        SVGGeometryElement: { value: SVGGeometryElement, writable: true, configurable: true },
        SVGSVGElement: { value: SVGSVGElement, writable: true, configurable: true },
        DOMPointReadOnly: { value: DOMPointReadOnly, writable: true, configurable: true },
        DOMPoint: { value: DOMPoint, writable: true, configurable: true },
        DOMRectReadOnly: { value: DOMRectReadOnly, writable: true, configurable: true },
        DOMRect: { value: DOMRect, writable: true, configurable: true },
        DOMRectList: { value: DOMRectList, writable: true, configurable: true },
        DOMMatrixReadOnly: { value: DOMMatrixReadOnly, writable: true, configurable: true },
        DOMMatrix: { value: DOMMatrix, writable: true, configurable: true },
        SVGClipPathElement: { value: SVGClipPathElement, writable: true, configurable: true },
        SVGAnimatedEnumeration: { value: SVGAnimatedEnumeration, writable: true, configurable: true },
        SVGPatternElement: { value: SVGPatternElement, writable: true, configurable: true },
        SVGGradientElement: { value: SVGGradientElement, writable: true, configurable: true },
        SVGAnimatedTransformList: { value: SVGAnimatedTransformList, writable: true, configurable: true },
        SVGTransformList: { value: SVGTransformList, writable: true, configurable: true },
        SVGTransform: { value: SVGTransform, writable: true, configurable: true },
        HTMLCanvasElement: { value: HTMLCanvasElement, writable: true, configurable: true },
        HTMLDetailsElement: { value: HTMLDetailsElement, writable: true, configurable: true },
        HTMLDialogElement: { value: HTMLDialogElement, writable: true, configurable: true },
        HTMLIFrameElement: { value: HTMLIFrameElement, writable: true, configurable: true },
        HTMLImageElement: { value: HTMLImageElement, writable: true, configurable: true },
        HTMLInputElement: { value: HTMLInputElement, writable: true, configurable: true },
        HTMLLinkElement: { value: HTMLLinkElement, writable: true, configurable: true },
        HTMLScriptElement: { value: HTMLScriptElement, writable: true, configurable: true },
        Image: { value: Image, writable: true, configurable: true },
        ImageData: { value: ImageData, writable: true, configurable: true },
        HTMLObjectElement: { value: HTMLObjectElement, writable: true, configurable: true },
        HTMLTemplateElement: { value: HTMLTemplateElement, writable: true, configurable: true },
        HTMLTextAreaElement: { value: HTMLTextAreaElement, writable: true, configurable: true },
        CharacterData: { value: CharacterData, writable: true, configurable: true },
        Comment: { value: Comment, writable: true, configurable: true },
        Text: { value: Text, writable: true, configurable: true },
        DocumentFragment: { value: DocumentFragment, writable: true, configurable: true },
        Document: { value: Document, writable: true, configurable: true },
        XMLDocument: { value: XMLDocument, writable: true, configurable: true },
        XMLSerializer: { value: XMLSerializer, writable: true, configurable: true },
        CSSRule: { value: CSSRule, writable: true, configurable: true },
        CSSRuleList: { value: CSSRuleList, writable: true, configurable: true },
        CSSGroupingRule: { value: CSSGroupingRule, writable: true, configurable: true },
        CSSPageRule: { value: CSSPageRule, writable: true, configurable: true },
        CSSMarginRule: { value: CSSMarginRule, writable: true, configurable: true },
        CSSStyleRule: { value: CSSStyleRule, writable: true, configurable: true },
        CSSViewTransitionRule: { value: CSSViewTransitionRule, writable: true, configurable: true },
        CSSContainerRule: { value: CSSContainerRule, writable: true, configurable: true },
        CSSStyleSheet: { value: CSSStyleSheet, writable: true, configurable: true },
        StyleSheetList: { value: StyleSheetList, writable: true, configurable: true },
        console: { value: console, writable: true, configurable: true },
        performance: { value: performance, writable: true, configurable: true },
        document: { value: document, enumerable: true },
        window: { value: window, enumerable: true },
        self: { value: window, writable: true, configurable: true, enumerable: true },
        frames: { value: window, writable: true, configurable: true, enumerable: true },
        length: {
            get() { return native("frameWindowCount"); },
            set(value) {
                Object.defineProperty(this, "length", { value, writable: true, configurable: true, enumerable: true });
            },
            configurable: true,
            enumerable: true
        },
        parent: { get() { return wrapWindow(currentWindowContext()[1]); }, configurable: true, enumerable: true },
        top: { get() { return wrapWindow(currentWindowContext()[2]); }, enumerable: true },
        opener: { get() { return wrapWindow(currentWindowContext()[3]); }, configurable: true, enumerable: true },
        open: { value: open, writable: true, configurable: true },
        close: { value() { native("popupClose", currentWindowContext()[0]); }, writable: true, configurable: true },
        onpagereveal: { value: null, writable: true, configurable: true },
        onpageswap: { value: null, writable: true, configurable: true },
        onpageshow: { value: null, writable: true, configurable: true },
        onpagehide: { value: null, writable: true, configurable: true },
        PageTransitionEvent: { value: PageTransitionEvent, writable: true, configurable: true },
        PageRevealEvent: { value: PageRevealEvent, writable: true, configurable: true },
        PageSwapEvent: { value: PageSwapEvent, writable: true, configurable: true },
        Navigation: { value: Navigation, writable: true, configurable: true },
        NavigationActivation: { value: NavigationActivation, writable: true, configurable: true },
        NavigationHistoryEntry: { value: NavigationHistoryEntry, writable: true, configurable: true },
        navigation: { get() { return navigation; }, configurable: true },
        postMessage: { value: postMessage, writable: true, configurable: true },
        onmessage: { value: null, writable: true, configurable: true },
        BroadcastChannel: { value: BroadcastChannel, writable: true, configurable: true },
        location: {
            get() { return location; },
            set(value) { location.href = value; },
            enumerable: true,
        },
        onload: { value: onloadSource === null ? null : Function("event", onloadSource), writable: true, configurable: true },
        addEventListener: { value(type, callback, options) { addListener(window, type, callback, options); }, writable: true, configurable: true },
        removeEventListener: { value(type, callback, options) { removeListener(window, type, callback, options); }, writable: true, configurable: true },
        setTimeout: { value: setTimeout, writable: true, configurable: true },
        clearTimeout: { value: clearTimeout, writable: true, configurable: true },
        requestAnimationFrame: { value: requestAnimationFrame, writable: true, configurable: true },
        cancelAnimationFrame: { value: cancelAnimationFrame, writable: true, configurable: true },
        getComputedStyle: { value: getComputedStyle, writable: true, configurable: true },
        CSS: { value: CSS, writable: true, configurable: true }
    });
    function frameWindowIndex(key) {
        const digit = key.charCodeAt(0);
        if (!(digit >= 48 && digit <= 57)) return null;
        const index = number(key);
        return Number.isInteger(index) && index >= 0 && index < 0xffffffff && string(index) === key ? index : null;
    }

    // Resolve child indices and the document's IDs at access time. Own global properties
    // and lexical declarations keep their normal precedence.
    const namedProperties = create(Object.getPrototypeOf(window));
    Object.setPrototypeOf(window, new Proxy(namedProperties, {
        has(target, key) {
            if (has(target, key)) return true;
            if (typeof key !== "string") return false;
            const index = frameWindowIndex(key);
            return (index !== null && index < native("frameWindowCount")) || native("getElementById", key) !== null;
        },
        get(target, key, receiver) {
            if (has(target, key) || typeof key !== "string") return get(target, key, receiver);
            const index = frameWindowIndex(key);
            if (index !== null) {
                const frame = native("frameWindowAt", index);
                if (frame !== null) return wrapWindow(frame);
            }
            const id = native("getElementById", key);
            return id === null ? undefined : wrapNode(id);
        }
    }));
    for (const iface of [KeyboardEvent, Touch, TouchList, TouchEvent]) {
        Object.defineProperty(window, iface.name, {value: iface, configurable: true, writable: true});
    }
    const driverActions = new WeakMap();
    // The implicit mouse and one explicit name share the same native device.
    // Later action builders can select that name without resetting its position.
    let namedDriverMouse = null;
    let namedDriverTouch = null;

    function pointerActionState(action, sourceName) {
        const state = identity(action, driverActions);
        if (sourceName != null && sourceName !== state.pointerName) {
            throw new TypeError(state.pointerKind === "touch" ? "Unknown touch input source" : "Unknown mouse input source");
        }
        state.pointerName ??= null;
        state.pointerKind ??= "mouse";
        return state;
    }

    class DriverActions {
        constructor() { driverActions.set(this, { queue: [], pointerName: undefined, pointerKind: undefined }); }
        setContext(context) {
            identity(this, driverActions);
            if (context != null && context !== window) {
                throw new DOMException("Input requires the current window", "NotSupportedError");
            }
            return this;
        }
        addPointer(name, pointerType = "mouse") {
            const state = identity(this, driverActions);
            if ((pointerType !== "mouse" && pointerType !== "touch") || state.pointerKind !== undefined) {
                throw new DOMException("The input queue supports one mouse or touch source per action", "NotSupportedError");
            }
            state.pointerKind = pointerType;
            state.pointerName = name == null ? null : domString(name);
            return this;
        }
        pointerMove(x, y, options = {}) {
            const origin = options.origin ?? "viewport";
            const relative = origin === "pointer";
            const id = origin === "viewport" || relative ? null : identity(origin, nodeIds);
            x = Math.trunc(number(x));
            y = Math.trunc(number(y));
            if (!Number.isFinite(x) || !Number.isFinite(y)) throw new TypeError("Invalid pointer coordinates");
            const state = pointerActionState(this, options.sourceName);
            const operation = state.pointerKind === "touch" ? "testTouchMove" : "testPointerMove";
            state.queue.push([operation, x, y, id, relative]);
            return this;
        }
        pause(duration = 0, sourceType = "none", options = {}) {
            const state = identity(this, driverActions);
            const delay = number(duration);
            if (!Number.isSafeInteger(delay) || delay < 0) throw new TypeError("Invalid action pause duration");
            if (sourceType === "pointer") {
                pointerActionState(this, options.sourceName);
            } else if (sourceType !== "none" && (sourceType !== "key" || options.sourceName != null)) {
                throw new DOMException("The action source is unavailable", "NotSupportedError");
            }
            state.queue.push(["pause", delay]);
            return this;
        }
        keyDown(key) { return this.key(true, key); }
        keyUp(key) { return this.key(false, key); }
        key(pressed, key) {
            const { queue: actions } = identity(this, driverActions);
            if (typeof key !== "string" || [...key].length !== 1) throw new TypeError("Expected one Unicode key value");
            actions.push(["testKey", pressed, key]);
            return this;
        }
        pointerDown(options = {}) { return this.button(true, options); }
        pointerUp(options = {}) { return this.button(false, options); }
        button(pressed, options) {
            const button = number(options.button ?? 0);
            if (!Number.isInteger(button) || button < 0 || button > 2) {
                throw new TypeError("Invalid mouse button");
            }
            const state = pointerActionState(this, options.sourceName);
            if (state.pointerKind === "touch" && button !== 0) throw new TypeError("Invalid touch button");
            const operation = state.pointerKind === "touch" ? "testTouchButton" : "testPointerButton";
            state.queue.push([operation, pressed, button]);
            return this;
        }
        async send() {
            const state = identity(this, driverActions);
            const actions = state.queue.splice(0);
            const firstPointer = actions.findIndex(([kind]) => kind === "testPointerMove" ||
                kind === "testPointerButton" || kind === "testTouchMove" || kind === "testTouchButton");
            if (firstPointer !== -1 && state.pointerName !== null) {
                if (state.pointerKind === "touch") {
                    if (namedDriverTouch !== null && namedDriverTouch !== state.pointerName) {
                        throw new DOMException("The window already has a named touch source", "NotSupportedError");
                    }
                    namedDriverTouch = state.pointerName;
                } else {
                    if (namedDriverMouse !== null && namedDriverMouse !== state.pointerName) {
                        throw new DOMException("The window already has a named mouse source", "NotSupportedError");
                    }
                    namedDriverMouse = state.pointerName;
                }
            }
            for (const [index, action] of actions.entries()) {
                if (action[0] === "pause") {
                    await new Promise(resolve => setTimeout(resolve, action[1]));
                    continue;
                }
                const delay = index === firstPointer ? native("testPointerInputDelay") : 0;
                await new Promise(resolve => setTimeout(resolve, delay));
                const error = native(...action);
                if (error !== null) throw new Error(error);
            }
            // Native events are dispatched before this next task and its microtasks.
            await new Promise(resolve => setTimeout(resolve, 0));
        }
    }

    async function blessDriverWindow(intent, action, context = null) {
        if (context != null && context !== window) {
            throw new DOMException("Input requires the current window", "NotSupportedError");
        }
        const button = document.createElement("button");
        button.textContent = `Allow ${domString(intent)}`;
        const container = document.body ?? document.documentElement;
        let receivedTrustedClick = false;
        function confirmClick(event) { if (event.isTrusted) receivedTrustedClick = true; }
        button.addEventListener("click", confirmClick);
        try {
            container.appendChild(button);
            let rect = button.getClientRects()[0];
            if (!rect || rect.right <= 0 || rect.bottom <= 0 ||
                rect.left >= window.innerWidth || rect.top >= window.innerHeight) {
                button.scrollIntoView({ behavior: "instant", block: "end", inline: "nearest" });
                rect = button.getClientRects()[0];
            }
            if (!rect) throw new DOMException("The interaction button has no visible bounds", "InvalidStateError");
            const x = Math.floor((Math.max(0, rect.left) + Math.min(window.innerWidth, rect.right)) / 2);
            const y = Math.floor((Math.max(0, rect.top) + Math.min(window.innerHeight, rect.bottom)) / 2);
            if (!button.contains(document.elementFromPoint(x, y))) {
                throw new DOMException("The interaction button is obscured", "InvalidStateError");
            }
            await new DriverActions().pointerMove(0, 0, { origin: button }).pointerDown().pointerUp().send();
            if (!receivedTrustedClick) {
                throw new DOMException("The interaction button did not receive a trusted click", "InvalidStateError");
            }
        } finally {
            button.removeEventListener("click", confirmClick);
            button.remove();
        }
        return typeof action === "function" ? action() : null;
    }

    async function setDriverWindowVisibility(hidden, context) {
        if ((context != null && context !== window) || window.top !== window) {
            throw new DOMException("Expected the current top-level browsing context", "NotSupportedError");
        }
        await new Promise(resolve => setTimeout(resolve, 0));
        native("testSetDocumentVisibility", hidden);
        // The native event and the view transition visibility steps run before
        // the next driver task.
        await new Promise(resolve => setTimeout(resolve, 0));
    }

    async function minimizeDriverWindow(context = null) {
        const rect = { x: 0, y: 0, width: native("viewportWidth"), height: native("viewportHeight") };
        await setDriverWindowVisibility(true, context);
        return rect;
    }

    async function restoreDriverWindow(rect, context = null) {
        if (rect === null || typeof rect !== "object") throw new TypeError("Expected a window rect");
        if (rect.x !== 0 || rect.y !== 0 || rect.width !== native("viewportWidth") ||
            rect.height !== native("viewportHeight")) {
            throw new DOMException("Expected the current window rect", "NotSupportedError");
        }
        await setDriverWindowVisibility(false, context);
        return rect;
    }

    let driverKeyRequests = Promise.resolve();
    function sendDriverKeys(element, keys) {
        const request = driverKeyRequests.then(() => sendDriverKeySequence(element, keys));
        driverKeyRequests = request.catch(() => {});
        return request;
    }
    async function sendDriverKeySequence(element, keys) {
        const id = identity(element, nodeIds);
        if (typeof keys !== "string") throw new TypeError("Expected a string of keys");
        const error = native("testPrepareSendKeys", id, keys);
        if (error !== null) throw new Error(error);

        const actions = new DriverActions();
        const modifiers = new Set();
        const shift = "\uE008";
        function releaseModifiers() {
            for (const key of [...modifiers].sort()) actions.keyUp(key);
            modifiers.clear();
        }
        for (const key of keys) {
            if (key === "\uE000") {
                releaseModifiers();
                continue;
            }
            if (key === shift || key === "\uE009" || key === "\uE00A" || key === "\uE03D") {
                actions.keyDown(key);
                modifiers.add(key);
                continue;
            }
            const shifted = /^[A-Z~!@#$%^&*()_+{}|:"<>?]$/.test(key);
            if (shifted && !modifiers.has(shift)) {
                actions.keyDown(shift);
                modifiers.add(shift);
            } else if (!shifted && modifiers.delete(shift)) {
                actions.keyUp(shift);
            }
            actions.keyDown(key).keyUp(key);
        }
        releaseModifiers();
        return actions.send();
    }

    const svgOnload = svgOnloadSource === null ? null : Function("event", svgOnloadSource);
    return function (phase, payload) {
        if (phase === "iframe-listener-add") {
            const [id, type, forward, options] = payload;
            const callback = event => forward(event, iframeEventTargets(event));
            addListener(eventTarget(id), type, callback, options);
            return callback;
        }
        if (phase === "iframe-listener-remove") {
            const [id, type, callback, capture] = payload;
            removeListener(eventTarget(id), type, callback, capture);
            return;
        }
        if (phase === "view-transition-update" || phase === "view-transition-end") {
            viewTransitionLifecycle(phase, payload);
            return;
        }
        if (phase === "pageshow" || phase === "pagehide") {
            const event = new PageTransitionEvent(phase, { bubbles: true, cancelable: true });
            identity(event, eventStates).isTrusted = true;
            dispatch(phase, window, event, [], null, document);
            return;
        }
        if (phase === "navigation-activation") {
            installNavigationActivation(payload);
            return;
        }
        if (phase === "pagereveal" || phase === "pageswap") {
            navigationViewTransitionEvent(phase, payload);
            return;
        }
        if (phase === "custom-element-reactions") {
            customElementReactions(payload);
            return;
        }
        if (phase === "iframe-pointer-capture") {
            return native("elementPointerCapture", ...payload);
        }
        if (phase === "install-test-driver") {
            Object.defineProperty(window, "test_driver", {
                value: {
                    Actions: DriverActions, send_keys: sendDriverKeys, bless: blessDriverWindow,
                    minimize_window: minimizeDriverWindow, set_window_rect: restoreDriverWindow
                },
                configurable: true, writable: true
            });
            return;
        }
        if (phase === "broadcast-message") {
            const [id, data, origin] = payload;
            const target = broadcastReceivers.get(id);
            if (target === undefined) return;
            let event;
            try {
                event = new MessageEvent("message", { origin });
                identity(event, messageEventStates).data = decodeMessageRecords(data);
            } catch (_) {
                event = new MessageEvent("messageerror", { origin });
            }
            identity(event, eventStates).isTrusted = true;
            try { dispatch(event.type, target, event); }
            finally { refreshBroadcastReceiver(target); }
            return;
        }
        if (phase === "window-message") {
            const [source, data, origin, encoded] = payload;
            const event = new MessageEvent("message", { source: wrapWindow(source), origin });
            identity(event, messageEventStates).data = encoded ? decodeMessageRecords(data) : data;
            identity(event, eventStates).isTrusted = true;
            dispatch("message", window, event);
            return;
        }
        if (phase === "animation-finished") {
            const pending = finishedPromises.get(payload);
            if (pending !== undefined) {
                pending.fulfilled = true;
                pending.resolve(wrapAnimation(payload));
            }
            return;
        }
        if (phase === "native-event") {
            dispatchNative(parseJson(payload));
            return;
        }
        if (phase === "reftest-wait-paints") {
            // WPT's reftest executor signals an initially rendered page from
            // its second animation-frame callback while capture still waits.
            const root = document.documentElement;
            if (root !== null) requestAnimationFrame(() => requestAnimationFrame(() => {
                if (native("classContains", identity(root, nodeIds), "reftest-wait")) {
                    dispatch("TestRendered", root, new Event("TestRendered", {bubbles: true}), [document, window]);
                }
            }));
            return;
        }
        if (phase === "interactive") readiness = "interactive";
        if (phase === "DOMContentLoaded") dispatch(phase, document);
        if (phase === "load") {
            readiness = "complete";
            if (svgOnload === null) {
                dispatch(phase, window);
            } else {
                const root = document.documentElement;
                try {
                    apply(svgOnload, root, [{ type: "load", target: root, currentTarget: root }]);
                } finally {
                    dispatch(phase, window);
                }
            }
        }
    };
})
