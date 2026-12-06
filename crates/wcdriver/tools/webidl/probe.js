function probeCases(first, rows, factories) {
  const instanceCache = new Map();
  const globalCache = new Map();

  function lookupGlobal(name) {
    if (!globalCache.has(name)) {
      let value = globalThis;
      for (const key of name.split(".")) {
        if (!objectLike(value)) break;
        value = value[key];
      }
      globalCache.set(name, value);
    }
    return globalCache.get(name);
  }

  function lookupInstance(name) {
    if (!instanceCache.has(name)) {
      let value;
      if (Object.hasOwn(factories, name)) {
        try { value = factories[name](); } catch (error) {}
      }
      instanceCache.set(name, value);
    }
    return instanceCache.get(name);
  }

  function objectLike(value) {
    return value !== null && (typeof value === "object" || typeof value === "function");
  }

  function member(holder, key, expected) {
    if (!objectLike(holder)) return "no-holder";
    let cursor = holder;
    for (let depth = 0; cursor !== null && depth < 32; depth++) {
      const own = Object.getOwnPropertyDescriptor(cursor, key);
      if (own !== undefined) {
        if (key === "toString" && cursor === Object.prototype) return "absent";
        if (expected === "method" && typeof own.value !== "function") return "wrong-type";
        return cursor === holder ? "own" : "inherit";
      }
      cursor = Object.getPrototypeOf(cursor);
    }
    // Host wrapper Proxies may make properties visible through their has
    // trap without reporting equivalent descriptors.
    if (key in holder) return "proxy";
    return "absent";
  }

  function observe(interfaceName, name, key, placement, expected, noInterfaceObject) {
    const holder = noInterfaceObject ? undefined : lookupGlobal(name);
    if (placement === "global") {
      if (holder === undefined) return ["absent"];
      return [typeof holder === expected && holder !== null ? "present" : "wrong-type"];
    }
    if (key.startsWith("@@")) key = Symbol[key.slice(2)];
    const prototype = objectLike(holder) ? holder.prototype : undefined;
    const instance = placement === "static" ? undefined : lookupInstance(interfaceName);
    const standard = placement === "static" ? holder : placement === "instance" ? instance : prototype;
    return [
      member(standard, key, expected),
      placement === "prototype" ? member(instance, key, expected) : "no-holder"
    ];
  }

  const results = rows.map(row => {
    try { return observe(...row); } catch (error) { return ["error"]; }
  });
  const environment = {
    url: window.location.href,
    SecureContext: typeof window.isSecureContext === "boolean" ? window.isSecureContext : null,
    CrossOriginIsolated: typeof window.crossOriginIsolated === "boolean" ? window.crossOriginIsolated : null,
    IsolatedContext: null
  };
  test(() => {
    assert_unreached("WCIDL " + JSON.stringify({ first, environment, results }));
  }, "Web IDL observations " + first);
}
