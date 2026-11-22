// The wcdriver testharness runs in BabyJS. The wcdriver runner
// puts it in place of /resources/testharness.js on testharness pages. Each
// subtest is recorded as a `div` in a hidden `#__wc_testharness` element
// (data-name, data-status, data-message), and `reftest-wait` (added by the
// runner so timers advance) leaves the root once every test has finished.
var __wc_th = { box: null, tests: [], queue: [], running: null, explicit: false, done: false, closing: false,
  loaded: false };

function __wc_th_box() {
  if (__wc_th.box === null) {
    var box = document.createElement("div");
    box.setAttribute("id", "__wc_testharness");
    box.setAttribute("style", "display:none");
    document.documentElement.appendChild(box);
    __wc_th.box = box;
  }
  return __wc_th.box;
}

function __wc_th_write(t) {
  t._el.setAttribute("data-status", t._status);
  t._el.setAttribute("data-message", t._message);
}

function format_value(v) {
  if (typeof v === "string") return "\"" + v + "\"";
  if (v === null) return "null";
  if (typeof v === "number" && v === 0 && 1 / v < 0) return "-0";
  if (Array.isArray(v)) {
    var parts = [];
    for (var i = 0; i < v.length; i++) parts.push(format_value(v[i]));
    return "[" + parts.join(", ") + "]";
  }
  try { return String(v); } catch (_) { return "<unprintable value>"; }
}

function __wc_th_same(a, b) {
  if (a === b) return a !== 0 || 1 / a === 1 / b;
  return a !== a && b !== b;
}

class AssertionError extends Error {
  constructor(message) {
    super(message);
    this.name = "AssertionError";
  }
}

function __wc_th_assert(ok, name, description, message) {
  if (!ok) {
    var text = name + ": " + (description ? description + " " : "") + message;
    throw new AssertionError(text);
  }
}

function __wc_th_error_text(e) {
  if (e !== null && typeof e === "object") {
    if (e.name === "AssertionError") return e.message;
    if (e.message !== undefined) return (e.name ? e.name + ": " : "") + e.message;
  }
  return typeof e === "string" ? e : format_value(e);
}

function assert_true(actual, description) {
  __wc_th_assert(actual === true, "assert_true", description, "expected true got " + format_value(actual));
}
function assert_false(actual, description) {
  __wc_th_assert(actual === false, "assert_false", description, "expected false got " + format_value(actual));
}
function assert_own_property(object, key, description) {
  __wc_th_assert(Object.prototype.hasOwnProperty.call(object, key), "assert_own_property",
    description, "missing own property " + format_value(key));
}
function assert_not_own_property(object, key, description) {
  __wc_th_assert(!Object.prototype.hasOwnProperty.call(object, key), "assert_not_own_property",
    description, "unexpected own property " + format_value(key));
}
function __wc_th_inherits(object, key, description, assertion) {
  __wc_th_assert(object !== null && (typeof object === "object" || typeof object === "function"),
    assertion, description, "expected an object");
  __wc_th_assert(!Object.prototype.hasOwnProperty.call(object, key) && key in object,
    assertion, description, "expected inherited property " + format_value(key));
}
function assert_inherits(object, key, description) {
  __wc_th_inherits(object, key, description, "assert_inherits");
}
function assert_idl_attribute(object, key, description) {
  __wc_th_inherits(object, key, description, "assert_idl_attribute");
}
function assert_equals(actual, expected, description) {
  if (__wc_th_same(actual, expected)) return;
  __wc_th_assert(false, "assert_equals", description,
    "expected " + format_value(expected) + " but got " + format_value(actual));
}
function assert_not_equals(actual, expected, description) {
  if (!__wc_th_same(actual, expected)) return;
  __wc_th_assert(false, "assert_not_equals", description,
    "got disallowed value " + format_value(actual));
}
function assert_regexp_match(actual, expected, description) {
  if (expected.test(actual)) return;
  __wc_th_assert(false, "assert_regexp_match", description,
    "expected " + format_value(expected) + " but got " + format_value(actual));
}
function assert_approx_equals(actual, expected, epsilon, description) {
  __wc_th_assert(typeof actual === "number", "assert_approx_equals", description,
    "expected a number but got " + format_value(actual));
  __wc_th_assert(Math.abs(actual - expected) <= epsilon, "assert_approx_equals", description,
    "expected " + format_value(expected) + " +/- " + format_value(epsilon) + " but got " + format_value(actual));
}
function assert_less_than(actual, expected, description) {
  __wc_th_assert(actual < expected, "assert_less_than", description,
    "expected a number less than " + format_value(expected) + " but got " + format_value(actual));
}
function assert_greater_than(actual, expected, description) {
  __wc_th_assert(actual > expected, "assert_greater_than", description,
    "expected a number greater than " + format_value(expected) + " but got " + format_value(actual));
}
function assert_less_than_equal(actual, expected, description) {
  __wc_th_assert(actual <= expected, "assert_less_than_equal", description,
    "expected a number less than or equal to " + format_value(expected) + " but got " + format_value(actual));
}
function assert_greater_than_equal(actual, expected, description) {
  __wc_th_assert(actual >= expected, "assert_greater_than_equal", description,
    "expected a number greater than or equal to " + format_value(expected) + " but got " + format_value(actual));
}
function assert_between_inclusive(actual, lower, upper, description) {
  __wc_th_assert(actual >= lower && actual <= upper, "assert_between_inclusive", description,
    "expected a number in [" + format_value(lower) + ", " + format_value(upper) + "] but got " + format_value(actual));
}
function assert_in_array(actual, expected, description) {
  __wc_th_assert(expected.indexOf(actual) !== -1, "assert_in_array", description,
    "value " + format_value(actual) + " not in array " + format_value(expected));
}
function assert_array_equals(actual, expected, description) {
  __wc_th_assert(actual.length === expected.length, "assert_array_equals", description,
    "lengths differ, expected array " + format_value(expected) + " length " + expected.length +
    ", got " + format_value(actual) + " length " + actual.length);
  for (var i = 0; i < actual.length; i++) {
    __wc_th_assert(__wc_th_same(actual[i], expected[i]), "assert_array_equals", description,
      "expected property " + i + " to be " + format_value(expected[i]) + " but got " + format_value(actual[i]) +
      " (expected array " + format_value(expected) + " got " + format_value(actual) + ")");
  }
}
function assert_array_approx_equals(actual, expected, epsilon, description) {
  __wc_th_assert(actual.length === expected.length, "assert_array_approx_equals", description,
    "lengths differ, expected " + expected.length + " got " + actual.length);
  for (var i = 0; i < actual.length; i++) {
    __wc_th_assert(Math.abs(actual[i] - expected[i]) <= epsilon, "assert_array_approx_equals", description,
      "expected property " + i + " to be " + format_value(expected[i]) + " +/- " + format_value(epsilon) +
      " but got " + format_value(actual[i]));
  }
}
function assert_implements(condition, description) {
  __wc_th_assert(!!condition, "assert_implements", description, "");
}
function assert_implements_optional(condition, description) {
  __wc_th_assert(!!condition, "assert_implements_optional", description, "");
}
function assert_unreached(description) {
  __wc_th_assert(false, "assert_unreached", description, "Reached unreachable code");
}
function __wc_th_check_js_error(error, constructor, description, assertion) {
  if (error instanceof AssertionError) throw error;
  __wc_th_assert(typeof constructor === "function", assertion, description, "expected an Error constructor");
  var parent = constructor;
  while (parent && !(typeof parent === "function" && parent.name === "Error")) {
    parent = Object.getPrototypeOf(parent);
  }
  __wc_th_assert(!!parent, assertion, description, "expected an Error constructor");
  if (error !== null && typeof error === "object" &&
      error.constructor === constructor && error.name === constructor.name) return;
  __wc_th_assert(false, assertion, description, "expected " + constructor.name + " but got " + format_value(error));
}
function __wc_th_check_exact_error(error, expected, description, assertion) {
  if (error instanceof AssertionError) throw error;
  if (__wc_th_same(error, expected)) return;
  __wc_th_assert(false, assertion, description, "expected " + format_value(expected) + " but got " + format_value(error));
}
function assert_throws_js(constructor, func, description) {
  try { func(); } catch (error) {
    return __wc_th_check_js_error(error, constructor, description, "assert_throws_js");
  }
  __wc_th_assert(false, "assert_throws_js", description, "function did not throw");
}
function assert_throws_exactly(expected, func, description) {
  try { func(); } catch (error) {
    return __wc_th_check_exact_error(error, expected, description, "assert_throws_exactly");
  }
  __wc_th_assert(false, "assert_throws_exactly", description, "function did not throw");
}

class EventWatcher {
  constructor(test, node, eventTypes, timeoutPromise) {
    if (typeof eventTypes === "string") eventTypes = [eventTypes];
    var waiting = null;

    var handler = test.step_func(function (event) {
      assert_true(waiting !== null, "Unexpected " + event.type + " event");
      assert_equals(event.type, waiting.types[waiting.index], "Event order");
      if (waiting.recorded !== null) waiting.recorded.push(event);
      waiting.index++;
      if (waiting.index < waiting.types.length) return;

      var completed = waiting;
      waiting = null;
      completed.resolve(completed.recorded === null ? event : completed.recorded);
    });

    for (var i = 0; i < eventTypes.length; i++) {
      node.addEventListener(eventTypes[i], handler);
    }

    this.wait_for = function (types, options) {
      if (waiting !== null) return Promise.reject("Already waiting for events");
      if (typeof types === "string") types = [types];
      return new Promise(function (resolve) {
        var pending = {
          types: types,
          index: 0,
          resolve: resolve,
          recorded: options && options.record === "all" ? [] : null
        };
        waiting = pending;
        if (timeoutPromise) {
          timeoutPromise().then(test.step_func(function () {
            if (waiting === pending) assert_unreached("Timed out waiting for " + types[pending.index]);
          }));
        }
      });
    };

    this.stop_watching = function () {
      for (var i = 0; i < eventTypes.length; i++) {
        node.removeEventListener(eventTypes[i], handler);
      }
    };
    test.add_cleanup(this.stop_watching);
  }
}

function __wc_th_check_dom_error(exception, type, constructor, description, assertion) {
  if (exception instanceof AssertionError) throw exception;
  __wc_th_assert(exception instanceof constructor, assertion, description,
    "expected a DOMException but got " + format_value(exception));
  var code = typeof type === "number" ? type : constructor[type];
  var matches = typeof code === "number" && code !== 0
    ? exception.code === code : typeof type === "string" && exception.name === type;
  __wc_th_assert(matches, assertion, description,
    "expected " + type + " but got " + exception.name + " (" + exception.code + ")");
}

function assert_throws_dom(type, funcOrConstructor, descriptionOrFunc, maybeDescription) {
  var explicit = funcOrConstructor === DOMException;
  var func = explicit ? descriptionOrFunc : funcOrConstructor;
  var description = explicit ? maybeDescription : descriptionOrFunc;
  try { func(); } catch (exception) {
    return __wc_th_check_dom_error(exception, type, DOMException, description, "assert_throws_dom");
  }
  __wc_th_assert(false, "assert_throws_dom", description, "function did not throw");
}

function __wc_th_new(name) {
  var el = document.createElement("div");
  el.setAttribute("data-name", "" + name);
  __wc_th_box().appendChild(el);
  var t = { name: name, _status: "NOTRUN", _message: "", _el: el, _cleanups: [] };
  t.step = function (f, self_, a, b, c) {
    if (t._status !== "RUNNING") return undefined;
    try {
      return f(a, b, c);
    } catch (e) {
      __wc_th_finish(t, "FAIL", __wc_th_error_text(e));
    }
    return undefined;
  };
  t.step_func = function (f) {
    return function (a, b, c) { return t.step(f, t, a, b, c); };
  };
  t.step_func_done = function (f) {
    return function (a, b, c) {
      if (f) t.step(f, t, a, b, c);
      t.done();
    };
  };
  t.unreached_func = function (description) {
    return function () { t.step(function () { assert_unreached(description); }); };
  };
  t.step_timeout = function (f, ms) {
    return setTimeout(t.step_func(f), ms);
  };
  t.add_cleanup = function (f) { t._cleanups.push(f); };
  t.done = function () {
    if (t._status === "RUNNING") __wc_th_finish(t, "PASS", "");
  };
  __wc_th.tests.push(t);
  __wc_th_write(t);
  return t;
}

function __wc_th_finish(t, status, message) {
  if (t._status !== "RUNNING") return;
  t._status = "CLEANING";
  var promiseTest = __wc_th.running === t;
  var pending = [];
  var failures = [];
  for (var i = 0; i < t._cleanups.length; i++) {
    try {
      var result = t._cleanups[i]();
      if (!promiseTest || result === undefined) continue;
      if (result === null || typeof result.then !== "function") {
        throw new TypeError("Expected cleanup to return undefined or a thenable");
      }
      pending.push(Promise.resolve(result).catch(function (error) { failures.push(error); }));
    } catch (error) {
      if (promiseTest) failures.push(error);
    }
  }
  t._cleanups.length = 0;

  function complete() {
    t._status = status;
    t._message = message;
    __wc_th_write(t);
    if (failures.length !== 0) {
      __wc_th_harness_failed("data-harness-cleanup-error", t.name + ": " + __wc_th_error_text(failures[0]));
      return;
    }
    if (promiseTest) {
      __wc_th.running = null;
      Promise.resolve().then(__wc_th_next);
    }
    __wc_th_check();
  }

  if (pending.length === 0) complete();
  else Promise.all(pending).then(complete);
}

function __wc_th_start(t) {
  t._status = "RUNNING";
  __wc_th_write(t);
}

var __wc_th_test = function test(func, name) {
  var t = __wc_th_new(name);
  __wc_th_start(t);
  t.step(func, t, t);
  t.done();
  return t;
};
Object.defineProperty(globalThis, "test", {
  value: __wc_th_test, writable: true, configurable: true, enumerable: true
});

function async_test(func, name) {
  var t;
  if (typeof func === "function") {
    t = __wc_th_new(name);
    __wc_th_start(t);
    t.step(func, t, t);
  } else {
    t = __wc_th_new(func);
    __wc_th_start(t);
  }
  return t;
}

function promise_test(func, name) {
  var t = __wc_th_new(name);
  __wc_th_enqueue({ t: t, f: func });
  return t;
}

function promise_setup(func, properties) {
  if (typeof func !== "function") {
    __wc_th_setup_failed("expected a setup function");
    return;
  }
  __wc_th_enqueue({ t: null, f: func, properties: properties });
}

function __wc_th_enqueue(job) {
  if (__wc_th.closing) return;
  __wc_th.queue.push(job);
  if (__wc_th.running === null && __wc_th.queue.length === 1) Promise.resolve().then(__wc_th_next);
}

function __wc_th_setup_failed(reason) {
  __wc_th_harness_failed("data-harness-error", __wc_th_error_text(reason));
}

function __wc_th_harness_failed(attribute, message) {
  if (__wc_th.closing) return;
  __wc_th_box().setAttribute(attribute, message);
  __wc_th.queue.length = 0;
  __wc_th.running = null;
  __wc_th.closing = true;
  document.documentElement.classList.remove("reftest-wait");
}

function __wc_th_run_setup(job) {
  __wc_th.running = job;
  try {
    setup(job.properties);
    var func = job.f;
    var result = func();
    if (result === null || result === undefined || typeof result.then !== "function") {
      throw new TypeError("setup must return a thenable");
    }
    Promise.resolve(result).then(function () {
      __wc_th.running = null;
      __wc_th_next();
    }, __wc_th_setup_failed);
  } catch (error) {
    __wc_th_setup_failed(error);
  }
}

function __wc_th_next() {
  if (__wc_th.closing || __wc_th.running !== null || __wc_th.queue.length === 0) {
    __wc_th_check();
    return;
  }
  var job = __wc_th.queue.shift();
  if (job.t === null) {
    __wc_th_run_setup(job);
    return;
  }
  var t = job.t;
  __wc_th.running = t;
  __wc_th_start(t);
  var p;
  try {
    p = job.f(t);
  } catch (e) {
    __wc_th_finish(t, "FAIL", __wc_th_error_text(e));
    return;
  }
  if (p === null || p === undefined || typeof p.then !== "function") {
    __wc_th_finish(t, "FAIL", "promise_test: test body must return a 'thenable' object");
    return;
  }
  p.then(function () { __wc_th_finish(t, "PASS", ""); },
    function (e) { __wc_th_finish(t, "FAIL", __wc_th_error_text(e)); });
}

function promise_rejects_js(t, constructor, promise, description) {
  return Promise.resolve(promise).then(function () {
    __wc_th_assert(false, "promise_rejects_js", description, "promise fulfilled");
  }, function (reason) {
    __wc_th_check_js_error(reason, constructor, description, "promise_rejects_js");
  });
}
function promise_rejects_dom(t, type, promiseOrConstructor, descriptionOrPromise, maybeDescription) {
  var explicit = typeof promiseOrConstructor === "function" && promiseOrConstructor.name === "DOMException";
  var constructor = explicit ? promiseOrConstructor : DOMException;
  var promise = explicit ? descriptionOrPromise : promiseOrConstructor;
  var description = explicit ? maybeDescription : descriptionOrPromise;
  __wc_th_assert(explicit || maybeDescription === undefined, "promise_rejects_dom", description,
    "an additional argument requires the DOMException constructor");
  return Promise.resolve(promise).then(function () {
    __wc_th_assert(false, "promise_rejects_dom", description, "promise fulfilled");
  }, function (reason) {
    __wc_th_check_dom_error(reason, type, constructor, description, "promise_rejects_dom");
  });
}
function promise_rejects_exactly(t, expected, promise, description) {
  return Promise.resolve(promise).then(function () {
    __wc_th_assert(false, "promise_rejects_exactly", description, "promise fulfilled");
  }, function (reason) {
    __wc_th_check_exact_error(reason, expected, description, "promise_rejects_exactly");
  });
}

function generate_tests(func, args) {
  for (var i = 0; i < args.length; i++) {
    var entry = args[i];
    __wc_th_test(function () { func(...entry.slice(1)); }, entry[0]);
  }
}

function step_timeout(f, ms) { return setTimeout(f, ms); }

function setup(options) {
  if (typeof options === "function") {
    options();
  } else if (options && options.explicit_done) {
    __wc_th.explicit = true;
  }
}

function done() {
  __wc_th.done = true;
  __wc_th_check();
}

function add_completion_callback(f) {}
function add_result_callback(f) {}

// The harness is complete once the page loaded, every test finished and
// (with `explicit_done`) `done()` ran: the wait then ends.
function __wc_th_check() {
  if (!__wc_th.loaded || __wc_th.closing) return;
  if (__wc_th.explicit && !__wc_th.done) return;
  if (__wc_th.running !== null || __wc_th.queue.length > 0) return;
  for (var i = 0; i < __wc_th.tests.length; i++) {
    var status = __wc_th.tests[i]._status;
    if (status === "RUNNING" || status === "CLEANING") return;
  }
  __wc_th.closing = true;
  document.documentElement.classList.remove("reftest-wait");
}

window.addEventListener("load", function () {
  setTimeout(function () {
    __wc_th.loaded = true;
    __wc_th_check();
  }, 0);
});
