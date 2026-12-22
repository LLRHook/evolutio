(() => {
  const TOKEN_KEY = "evo_keeper_token";

  // Extract the keeper token from the URL fragment (#token) and immediately remove it from the URL.
  if (location.hash && location.hash.length > 1) {
    const raw = location.hash.slice(1).trim();
    if (raw) {
      sessionStorage.setItem(TOKEN_KEY, raw);
    }
    history.replaceState(null, "", location.pathname + location.search);
  }

  function keeperToken() {
    return sessionStorage.getItem(TOKEN_KEY) || "";
  }

  const page = document.body.dataset.page || "";
  const statusEl = document.getElementById("status-line");

  function setStatus(msg, isError = false) {
    if (!statusEl) return;
    statusEl.textContent = msg;
    statusEl.classList.toggle("error", Boolean(isError));
  }

  async function api(path, opts = {}) {
    const res = await fetch(path, {
      credentials: "omit",
      headers: {
        "content-type": "application/json",
        "x-evolutio-keeper": keeperToken(),
        ...(opts.headers || {}),
      },
      ...opts,
    });
    const text = await res.text();
    let data = {};
    try {
      data = text ? JSON.parse(text) : {};
    } catch {
      data = { error: text };
    }
    if (!res.ok) {
      throw new Error(data.error || `Request failed (${res.status})`);
    }
    return data;
  }

  const doneBtn = document.getElementById("done-btn");
  if (doneBtn) {
    doneBtn.addEventListener("click", async () => {
      try {
        const res = await api("/api/done", { method: "POST", body: "{}" });
        if (!res.returned) {
          setStatus("You can switch back to the game tab in your browser.");
        }
      } catch (err) {
        setStatus(err.message, true);
      }
    });
  }

  if (page === "minds") {
    initMinds();
  } else if (page === "limits") {
    initLimits();
  } else if (page === "recovery") {
    initRecovery();
  }

  function formatArgsLines(arr) {
    if (!Array.isArray(arr) || arr.length === 0) return "";
    return arr.map((a) => (a === "" ? '""' : String(a))).join("\n");
  }

  function parseArgsLines(text) {
    const trimmed = text.replace(/\r\n/g, "\n");
    if (!trimmed.trim()) return [];
    const lines = trimmed.split("\n");
    // Drop trailing empty line caused by a final newline, keep explicit `""` as empty string arg.
    while (lines.length > 0 && lines[lines.length - 1] === "") {
      lines.pop();
    }
    return lines.map((line) => (line === '""' ? "" : line));
  }

  function initMinds() {
    const listEl = document.getElementById("minds-list");
    const discoveredEl = document.getElementById("discovered-list");
    const backendNote = document.getElementById("secret-backend-note");
    const refreshDiscoverBtn = document.getElementById("discover-btn");
    const kindButtons = Array.from(document.querySelectorAll("[data-kind-choice]"));
    const form = document.getElementById("add-mind-form");
    const kindInput = document.getElementById("mind-kind");
    const nameInput = document.getElementById("mind-name");
    const urlField = document.getElementById("field-url");
    const urlInput = document.getElementById("mind-url");
    const keyField = document.getElementById("field-key");
    const keyInput = document.getElementById("mind-key");
    const modelField = document.getElementById("field-model");
    const modelInput = document.getElementById("mind-model");
    const modelDatalist = document.getElementById("model-options");
    const loadModelsBtn = document.getElementById("load-models-btn");
    const cmdField = document.getElementById("field-command");
    const cmdInput = document.getElementById("mind-command");
    const argsField = document.getElementById("field-args");
    const argsInput = document.getElementById("mind-args");
    const formFields = document.getElementById("add-mind-fields");

    const defaultUrls = {
      anthropic: "https://api.anthropic.com",
      gemini: "https://generativelanguage.googleapis.com",
      openai: "https://api.openai.com/v1",
      command: "",
    };

    function selectKind(kind, prefill = null) {
      kindInput.value = kind;
      for (const btn of kindButtons) {
        btn.setAttribute("aria-pressed", String(btn.dataset.kindChoice === kind));
      }
      formFields.classList.remove("hidden");
      const isCmd = kind === "command";
      urlField.classList.toggle("hidden", isCmd);
      keyField.classList.toggle("hidden", isCmd);
      modelField.classList.toggle("hidden", isCmd);
      cmdField.classList.toggle("hidden", !isCmd);
      argsField.classList.toggle("hidden", !isCmd);

      if (prefill) {
        nameInput.value = prefill.label || "";
        urlInput.value = prefill.base_url || defaultUrls[kind] || "";
        modelInput.value = (prefill.models && prefill.models[0]) || "";
        cmdInput.value = prefill.command || "";
        argsInput.value = formatArgsLines(prefill.args || []);
        keyInput.value = "";
        keyInput.placeholder = prefill.env_var
          ? `Leave blank to import from ${prefill.env_var}`
          : "Paste your secret key (optional for local servers)";
        form.dataset.importEnv = prefill.env_var || "";
      } else {
        urlInput.value = defaultUrls[kind] || "";
        argsInput.value = "";
        keyInput.placeholder = "Paste your secret key (optional for local servers)";
        form.dataset.importEnv = "";
      }
      nameInput.focus();
    }

    for (const btn of kindButtons) {
      btn.addEventListener("click", () => selectKind(btn.dataset.kindChoice));
    }

    async function loadMinds() {
      const data = await api("/api/minds");
      if (data.secretBackend === "file") {
        backendNote.textContent =
          "Your computer's keychain was not available, so access keys are kept in a private file only your account can read.";
      } else {
        backendNote.textContent =
          "Access keys are stored in your operating system's keychain and are never visible to the game.";
      }

      listEl.innerHTML = "";
      if (!data.minds || data.minds.length === 0) {
        const li = document.createElement("li");
        li.className = "note";
        li.textContent =
          "No mind is connected yet. The game still runs on its own, and you can connect a mind below whenever you want to make wishes.";
        listEl.appendChild(li);
        return;
      }

      for (const mind of data.minds) {
        const li = document.createElement("li");
        li.className = "row";

        const main = document.createElement("div");
        main.className = "row-main";
        const title = document.createElement("div");
        title.className = "row-title";
        title.textContent = mind.name;
        if (data.active === mind.id) {
          const badge = document.createElement("span");
          badge.className = "badge";
          badge.textContent = "Active";
          title.appendChild(badge);
        }
        const meta = document.createElement("div");
        meta.className = "row-meta";
        const detail =
          mind.kind === "command"
            ? `Command: ${mind.command}`
            : `${mind.kind} — ${mind.model || "no model chosen"}`;
        meta.textContent = mind.hasKey ? `${detail} (key saved)` : detail;
        main.append(title, meta);

        const actions = document.createElement("div");
        actions.className = "row-actions";

        if (data.active !== mind.id) {
          const useBtn = document.createElement("button");
          useBtn.type = "button";
          useBtn.className = "primary";
          useBtn.textContent = "Use this mind";
          useBtn.addEventListener("click", async () => {
            try {
              await api("/api/minds/select", {
                method: "POST",
                body: JSON.stringify({ id: mind.id }),
              });
              setStatus(`Now using ${mind.name}.`);
              await loadMinds();
            } catch (err) {
              setStatus(err.message, true);
            }
          });
          actions.appendChild(useBtn);
        }

        const testBtn = document.createElement("button");
        testBtn.type = "button";
        testBtn.textContent = "Test";
        testBtn.addEventListener("click", async () => {
          setStatus(`Testing ${mind.name}...`);
          try {
            const res = await api("/api/minds/test", {
              method: "POST",
              body: JSON.stringify({ id: mind.id }),
            });
            setStatus(
              res.reply ? `${mind.name} answered: ${res.reply}` : `${mind.name} answered cleanly.`
            );
          } catch (err) {
            setStatus(err.message, true);
          }
        });
        actions.appendChild(testBtn);

        const rmBtn = document.createElement("button");
        rmBtn.type = "button";
        rmBtn.className = "quiet";
        rmBtn.textContent = "Remove";
        rmBtn.addEventListener("click", async () => {
          try {
            await api("/api/minds/remove", {
              method: "POST",
              body: JSON.stringify({ id: mind.id }),
            });
            setStatus(`Removed ${mind.name}.`);
            await loadMinds();
          } catch (err) {
            setStatus(err.message, true);
          }
        });
        actions.appendChild(rmBtn);

        li.append(main, actions);
        listEl.appendChild(li);
      }
    }

    async function runDiscovery() {
      discoveredEl.innerHTML = '<li class="note">Looking for local servers, tools and keys...</li>';
      try {
        const res = await api("/api/minds/discover");
        discoveredEl.innerHTML = "";
        if (!res.found || res.found.length === 0) {
          const li = document.createElement("li");
          li.className = "note";
          li.textContent =
            "Nothing was found automatically. You can connect any mind manually below.";
          discoveredEl.appendChild(li);
          return;
        }
        for (const item of res.found) {
          const li = document.createElement("li");
          li.className = "row";
          const main = document.createElement("div");
          main.className = "row-main";
          const title = document.createElement("div");
          title.className = "row-title";
          title.textContent = item.label;
          const meta = document.createElement("div");
          meta.className = "row-meta";
          if (item.source === "local") {
            meta.textContent = item.models.length
              ? `Running on this computer (${item.models.length} models ready)`
              : "Running on this computer";
          } else if (item.source === "command") {
            meta.textContent = "Command-line assistant with shell, file, search and MCP tools off";
          } else {
            meta.textContent = "Access key already set in your environment";
          }
          main.append(title, meta);

          const actions = document.createElement("div");
          actions.className = "row-actions";
          const pick = document.createElement("button");
          pick.type = "button";
          pick.textContent = "Set up";
          pick.addEventListener("click", () => {
            selectKind(item.kind, item);
            setStatus(`Ready to finish setting up ${item.label}.`);
          });
          actions.appendChild(pick);
          li.append(main, actions);
          discoveredEl.appendChild(li);
        }
      } catch (err) {
        discoveredEl.innerHTML = "";
        setStatus(err.message, true);
      }
    }

    loadModelsBtn.addEventListener("click", async () => {
      setStatus("Asking the server for its available models...");
      try {
        const res = await api("/api/minds/models", {
          method: "POST",
          body: JSON.stringify({
            kind: kindInput.value,
            base_url: urlInput.value.trim(),
            api_key: keyInput.value.trim(),
            import_env: form.dataset.importEnv || "",
          }),
        });
        modelDatalist.innerHTML = "";
        for (const m of res.models || []) {
          const opt = document.createElement("option");
          opt.value = m;
          modelDatalist.appendChild(opt);
        }
        if (res.models && res.models.length > 0 && !modelInput.value) {
          modelInput.value = res.models[0];
        }
        setStatus(`Found ${(res.models || []).length} models.`);
      } catch (err) {
        setStatus(err.message, true);
      }
    });

    form.addEventListener("submit", async (e) => {
      e.preventDefault();
      const kind = kindInput.value;
      if (!kind) {
        setStatus("Choose a kind of mind first.", true);
        return;
      }
      const args = parseArgsLines(argsInput.value);
      try {
        const res = await api("/api/minds/add", {
          method: "POST",
          body: JSON.stringify({
            name: nameInput.value.trim(),
            kind,
            base_url: urlInput.value.trim(),
            model: modelInput.value.trim(),
            command: cmdInput.value.trim(),
            args,
            api_key: keyInput.value.trim(),
            import_env: form.dataset.importEnv || "",
            select: true,
          }),
        });
        keyInput.value = "";
        setStatus(`Saved ${res.mind.name} and selected it as your active mind.`);
        await loadMinds();
      } catch (err) {
        setStatus(err.message, true);
      }
    });

    refreshDiscoverBtn.addEventListener("click", runDiscovery);
    loadMinds();
    runDiscovery();
  }

  function initLimits() {
    const form = document.getElementById("limits-form");
    const mindCallsEl = document.getElementById("mind-calls-per-hour");
    const roundsEl = document.getElementById("rounds-per-wish");
    const askHourEl = document.getElementById("ask-per-hour");
    const askCharsEl = document.getElementById("ask-max-chars");
    const cmdTimeoutEl = document.getElementById("command-timeout-secs");

    api("/api/limits")
      .then((lim) => {
        mindCallsEl.value = lim.mind_calls_per_hour;
        roundsEl.value = lim.rounds_per_wish;
        askHourEl.value = lim.ask_per_hour;
        askCharsEl.value = lim.ask_max_chars;
        cmdTimeoutEl.value = lim.command_timeout_secs;
      })
      .catch((err) => setStatus(err.message, true));

    form.addEventListener("submit", async (e) => {
      e.preventDefault();
      try {
        await api("/api/limits", {
          method: "POST",
          body: JSON.stringify({
            mind_calls_per_hour: Number(mindCallsEl.value),
            rounds_per_wish: Number(roundsEl.value),
            ask_per_hour: Number(askHourEl.value),
            ask_max_chars: Number(askCharsEl.value),
            command_timeout_secs: Number(cmdTimeoutEl.value),
          }),
        });
        setStatus("Limits saved.");
      } catch (err) {
        setStatus(err.message, true);
      }
    });
  }

  function initRecovery() {
    const listEl = document.getElementById("lives-list");
    const showAllEl = document.getElementById("show-all-fates");

    async function loadLives() {
      const data = await api("/api/recovery");
      const showAll = showAllEl.checked;
      listEl.innerHTML = "";
      const lives = (data.lives || []).slice().reverse();
      const visible = lives.filter((l) => showAll || l.fate === "born");

      if (visible.length === 0) {
        const li = document.createElement("li");
        li.className = "note";
        li.textContent = "No versions recorded yet.";
        listEl.appendChild(li);
        return;
      }

      for (const life of visible) {
        const li = document.createElement("li");
        li.className = "row";

        const main = document.createElement("div");
        main.className = "row-main";
        const title = document.createElement("div");
        title.className = "row-title";
        title.textContent = life.title || "Untitled version";
        if (life.id === data.current) {
          const badge = document.createElement("span");
          badge.className = "badge";
          badge.textContent = "Living now";
          title.appendChild(badge);
        } else if (life.fate !== "born") {
          const badge = document.createElement("span");
          badge.className = "badge";
          badge.textContent =
            life.fate === "sibling"
              ? "Not chosen"
              : life.fate === "kept"
                ? "Kept edit"
                : "Did not survive";
          title.appendChild(badge);
        }

        const meta = document.createElement("div");
        meta.className = "row-meta";
        const wishPart = life.wish ? `Wish: "${life.wish}". ` : "";
        const notePart = life.note ? `${life.note} ` : "";
        meta.textContent = `${wishPart}${notePart}(by ${life.by})`;
        main.append(title, meta);

        const actions = document.createElement("div");
        actions.className = "row-actions";
        if (life.id !== data.current && life.fate !== "stillborn") {
          const btn = document.createElement("button");
          btn.type = "button";
          btn.className = "primary";
          btn.textContent = "Return to this version";
          btn.addEventListener("click", async () => {
            try {
              await api("/api/recovery/return", {
                method: "POST",
                body: JSON.stringify({ life: life.id }),
              });
              setStatus(`Returned to "${life.title}".`);
              await loadLives();
            } catch (err) {
              setStatus(err.message, true);
            }
          });
          actions.appendChild(btn);
        }

        li.append(main, actions);
        listEl.appendChild(li);
      }
    }

    showAllEl.addEventListener("change", loadLives);
    loadLives().catch((err) => setStatus(err.message, true));
  }
})();
