// Auto-loader for plug-in simulation rules in game/rules/*.js.
// Each rule module exports default `{ name, every, enabled?, apply(world) }` (or named exports).
// Rules with `enabled: false` stay loaded as examples without running.
// Safe to change: add hooks or pass extra context into `apply(world, ctx)`.

function candidateIdFromLocation() {
  const match = location.pathname.match(/^\/at\/([^/]+)\//);
  return match ? match[1] : "";
}

export async function loadRules() {
  const at = candidateIdFromLocation();
  const url = at ? `/api/rules?at=${encodeURIComponent(at)}` : "/api/rules";
  let filenames = [];
  try {
    const res = await fetch(url, { credentials: "same-origin" });
    if (!res.ok) return [];
    const data = await res.json();
    if (data && Array.isArray(data.rules)) {
      filenames = data.rules;
    }
  } catch {
    return [];
  }

  const loaded = [];
  for (const file of filenames) {
    if (typeof file !== "string" || !file.endsWith(".js")) continue;
    try {
      const mod = await import(`./rules/${encodeURIComponent(file)}`);
      const rule = mod.default || mod;
      if (!rule || typeof rule.apply !== "function") continue;
      if (rule.enabled === false) continue;
      loaded.push({
        name: String(rule.name || file.replace(/\.js$/, "")),
        every: Math.max(1, Math.trunc(Number(rule.every) || 1)),
        apply: rule.apply,
        lastStep: -1,
      });
    } catch (err) {
      console.error(`Rule ${file} failed to load:`, err);
    }
  }
  return loaded;
}

export function stepRules(rules, world, context) {
  if (!rules || rules.length === 0) return;
  const step = world.time;
  for (const rule of rules) {
    if (rule.disabled) continue;
    if (rule.lastStep < 0 || step - rule.lastStep >= rule.every) {
      rule.lastStep = step;
      try {
        rule.apply(world, context);
      } catch (err) {
        if (context && context.isTrial) throw err;
        rule.disabled = true;
        console.warn(`Rule "${rule.name}" paused after error:`, err);
        if (context && typeof context.onRuleError === "function") {
          context.onRuleError(rule.name, err);
        }
      }
    }
  }
}
