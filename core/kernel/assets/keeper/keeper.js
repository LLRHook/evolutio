(() => {
  const TOKEN_KEY = "evo_keeper_token";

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

  function countOf(n, word) {
    return `${n} ${word}${n === 1 ? "" : "s"}`;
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

  async function openExternal(url) {
    try {
      await api("/api/open-external", {
        method: "POST",
        body: JSON.stringify({ url }),
      });
    } catch (err) {
      setStatus(err.message, true);
    }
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
  } else if (page === "seeds") {
    initSeeds();
  } else if (page === "core") {
    initCore();
  }

  function formatArgsLines(arr) {
    if (!Array.isArray(arr) || arr.length === 0) return "";
    return arr.map((a) => (a === "" ? '""' : String(a))).join("\n");
  }

  function parseArgsLines(text) {
    const trimmed = text.replace(/\r\n/g, "\n");
    if (!trimmed.trim()) return [];
    const lines = trimmed.split("\n");
    while (lines.length > 0 && lines[lines.length - 1] === "") {
      lines.pop();
    }
    return lines.map((line) => (line === '""' ? "" : line));
  }

  function describeConnectionFailure(rawMessage, mode) {
    const msg = String(rawMessage || "Could not connect to this AI.");
    const lower = msg.toLowerCase();
    let next = "Check the details below and press Test again.";
    if (lower.includes("access key") || lower.includes("api key") || lower.includes("401") || lower.includes("403")) {
      next = "Check that you copied the whole secret key with no extra spaces, or create a fresh key on your provider's page and paste it below.";
    } else if (lower.includes("credit") || lower.includes("billing") || lower.includes("402")) {
      next = "Add credit on your provider's billing page, then press Test again.";
    } else if (lower.includes("sign in") || lower.includes("logged in")) {
      next = "Open the app on this computer and sign in to your account first, then press Test again.";
    } else if (lower.includes("model") || lower.includes("404") || lower.includes("not found")) {
      next = "Press Load models and choose one of the models shown for your account, then press Test again.";
    } else if (lower.includes("busy") || lower.includes("429") || lower.includes("rate")) {
      next = "Wait a few seconds and press Test again.";
    } else if (mode === "local" || lower.includes("could not reach") || lower.includes("running")) {
      next = "Make sure your local AI app (such as Ollama or LM Studio) is open and has at least one model downloaded, then press Check if it is running.";
    }
    return { title: msg, next };
  }

  function renderFeedback(el, { isError, title, next }) {
    el.innerHTML = "";
    el.classList.remove("hidden");
    el.classList.toggle("error", Boolean(isError));
    const t = document.createElement("div");
    t.className = "feedback-title";
    t.textContent = title;
    el.appendChild(t);
    if (next) {
      const n = document.createElement("div");
      n.className = "feedback-next";
      n.textContent = next;
      el.appendChild(n);
    }
  }

  function clearFeedback(el) {
    el.innerHTML = "";
    el.classList.add("hidden");
    el.classList.remove("error");
  }

  function describeConnectedMind(mind) {
    if (mind.kind === "command") {
      return "Runs using an app installed on this computer";
    }
    const url = (mind.base_url || "").toLowerCase();
    let provider = "AI service";
    if (mind.kind === "anthropic") provider = "Anthropic";
    else if (mind.kind === "gemini") provider = "Google Gemini";
    else if (url.includes("openrouter.ai")) provider = "OpenRouter";
    else if (url.includes("127.0.0.1") || url.includes("localhost")) provider = "Local AI on this computer";
    else if (mind.kind === "openai") provider = "OpenAI";
    const modelPart = mind.model ? ` — ${mind.model}` : "";
    const keyPart = mind.hasKey ? " (key saved)" : "";
    return `${provider}${modelPart}${keyPart}`;
  }

  function initMinds() {
    const connectedSection = document.getElementById("connected-section");
    const listEl = document.getElementById("minds-list");
    const stepChoose = document.getElementById("minds-step-choose");
    const stepSetup = document.getElementById("minds-step-setup");
    const stepOther = document.getElementById("minds-step-other");

    const foundSection = document.getElementById("found-section");
    const discoveredEl = document.getElementById("discovered-list");
    const servicesEl = document.getElementById("services-list");
    const discoverBtn = document.getElementById("discover-btn");
    const openOtherBtn = document.getElementById("open-other-btn");

    // Guided setup elements
    const setupBackBtn = document.getElementById("setup-back-btn");
    const setupHeading = document.getElementById("setup-heading");
    const setupSummary = document.getElementById("setup-summary");
    const setupGuide = document.getElementById("setup-guide");
    const setupForm = document.getElementById("setup-form");
    const setupFieldKey = document.getElementById("setup-field-key");
    const setupKeyHint = document.getElementById("setup-key-hint");
    const setupKey = document.getElementById("setup-key");
    const keychainInlineNote = document.getElementById("keychain-inline-note");
    const setupFieldLocal = document.getElementById("setup-field-local-url");
    const localAppBtns = Array.from(document.querySelectorAll("[data-local-app]"));
    const checkLocalBtn = document.getElementById("check-local-btn");
    const getOllamaBtn = document.getElementById("get-ollama-btn");
    const getLmStudioBtn = document.getElementById("get-lmstudio-btn");
    const setupFieldModel = document.getElementById("setup-field-model");
    const setupModelHint = document.getElementById("setup-model-hint");
    const setupModel = document.getElementById("setup-model");
    const setupModelOptions = document.getElementById("setup-model-options");
    const setupLoadModelsBtn = document.getElementById("setup-load-models-btn");
    const setupName = document.getElementById("setup-name");
    const setupFeedback = document.getElementById("setup-feedback");
    const setupSubmitBtn = document.getElementById("setup-submit-btn");
    const setupRetestBtn = document.getElementById("setup-retest-btn");

    // Expert "Other" elements
    const otherBackBtn = document.getElementById("other-back-btn");
    const otherKindBtns = Array.from(document.querySelectorAll("[data-kind-choice]"));
    const otherForm = document.getElementById("add-mind-form");
    const otherKind = document.getElementById("mind-kind");
    const otherName = document.getElementById("mind-name");
    const otherFieldUrl = document.getElementById("other-field-url");
    const otherUrl = document.getElementById("mind-url");
    const otherFieldKey = document.getElementById("other-field-key");
    const otherKey = document.getElementById("mind-key");
    const otherKeychainNote = document.getElementById("other-keychain-note");
    const otherFieldModel = document.getElementById("other-field-model");
    const otherModel = document.getElementById("mind-model");
    const otherModelOptions = document.getElementById("other-model-options");
    const otherLoadModelsBtn = document.getElementById("other-load-models-btn");
    const otherFieldCommand = document.getElementById("other-field-command");
    const otherCommand = document.getElementById("mind-command");
    const otherFieldArgs = document.getElementById("other-field-args");
    const otherArgs = document.getElementById("mind-args");
    const otherFeedback = document.getElementById("other-feedback");
    const otherSubmitBtn = document.getElementById("other-submit-btn");
    const otherRetestBtn = document.getElementById("other-retest-btn");

    let secretBackend = "keychain";
    let currentChoice = null;
    let draftMindId = null;
    let otherDraftMindId = null;

    // Alphabetical list of services on the main path. No provider is favoured in order or wording.
    const MAIN_SERVICES = [
      {
        id: "anthropic",
        title: "Anthropic (Claude)",
        cost: "Pay as you go (usually a few cents per wish)",
        detail: "Needs an Anthropic account and a secret access key. Sends your wishes to Anthropic's Claude models.",
        mode: "key",
        kind: "anthropic",
        baseUrl: "https://api.anthropic.com",
        keyUrl: "https://console.anthropic.com/",
        keyUrlLabel: "Open Anthropic to get a key",
        defaultName: "Anthropic",
      },
      {
        id: "gemini",
        title: "Google Gemini",
        cost: "Free tier or pay as you go",
        detail: "Needs a Google AI Studio secret access key. Sends your wishes to Google's Gemini models.",
        mode: "key",
        kind: "gemini",
        baseUrl: "https://generativelanguage.googleapis.com",
        keyUrl: "https://aistudio.google.com/",
        keyUrlLabel: "Open Google AI Studio to get a key",
        defaultName: "Google Gemini",
      },
      {
        id: "local",
        title: "Local AI on this computer (Ollama or LM Studio)",
        cost: "Free and private on your computer",
        detail: "No account or access key needed. Connects to Ollama or LM Studio running on this computer.",
        mode: "local",
        kind: "openai",
        baseUrl: "http://127.0.0.1:11434/v1",
        defaultName: "Ollama",
      },
      {
        id: "openai",
        title: "OpenAI (ChatGPT)",
        cost: "Pay as you go (usually a few cents per wish)",
        detail: "Needs an OpenAI account and a secret access key. Sends your wishes to OpenAI's models.",
        mode: "key",
        kind: "openai",
        baseUrl: "https://api.openai.com/v1",
        keyUrl: "https://platform.openai.com/",
        keyUrlLabel: "Open OpenAI to get a key",
        defaultName: "OpenAI",
      },
      {
        id: "openrouter",
        title: "OpenRouter",
        cost: "Pay as you go across many AI services",
        detail: "Needs an OpenRouter secret access key. Lets you pick from many AI models with one account.",
        mode: "key",
        kind: "openai",
        baseUrl: "https://openrouter.ai/api/v1",
        keyUrl: "https://openrouter.ai/",
        keyUrlLabel: "Open OpenRouter to get a key",
        defaultName: "OpenRouter",
      },
    ];

    function keychainNoteText() {
      if (secretBackend === "file") {
        return "Your computer's keychain is not available here, so this key is kept in a private file only your account can read. The game can never see it.";
      }
      return "Kept safely in your computer's keychain. The game itself can never read it.";
    }

    function showStep(step) {
      stepChoose.classList.toggle("hidden", step !== "choose");
      stepSetup.classList.toggle("hidden", step !== "setup");
      stepOther.classList.toggle("hidden", step !== "other");
      setStatus("");
    }

    function renderChoiceButton({ title, cost, detail, onClick, testId }) {
      const li = document.createElement("li");
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "choice-btn";
      if (testId) btn.dataset.choiceId = testId;

      const head = document.createElement("div");
      head.className = "choice-head";
      const t = document.createElement("span");
      t.className = "choice-title";
      t.textContent = title;
      const c = document.createElement("span");
      c.className = "choice-cost";
      c.textContent = cost;
      head.append(t, c);

      const d = document.createElement("span");
      d.className = "choice-detail";
      d.textContent = detail;

      btn.append(head, d);
      btn.addEventListener("click", onClick);
      li.appendChild(btn);
      return li;
    }

    function renderMainServices() {
      servicesEl.innerHTML = "";
      for (const svc of MAIN_SERVICES) {
        servicesEl.appendChild(
          renderChoiceButton({
            title: svc.title,
            cost: svc.cost,
            detail: svc.detail,
            testId: svc.id,
            onClick: () => openGuidedSetup({ ...svc }),
          })
        );
      }
    }

    function populateModelDatalist(datalistEl, inputEl, models) {
      datalistEl.innerHTML = "";
      for (const m of models || []) {
        const opt = document.createElement("option");
        opt.value = m;
        datalistEl.appendChild(opt);
      }
      if (models && models.length > 0 && !inputEl.value.trim()) {
        inputEl.value = models[0];
      }
    }

    function openGuidedSetup(choice) {
      currentChoice = choice;
      draftMindId = null;
      clearFeedback(setupFeedback);
      setupRetestBtn.classList.add("hidden");
      setupSubmitBtn.disabled = false;
      setupSubmitBtn.textContent = "Connect and test";

      setupHeading.textContent = `Connect ${choice.title}`;
      setupSummary.textContent = `${choice.cost}. ${choice.detail}`;
      setupName.value = choice.defaultName || choice.title;
      setupKey.value = "";
      setupModel.value = (choice.models && choice.models[0]) || "";
      populateModelDatalist(setupModelOptions, setupModel, choice.models || []);

      const isKeyMode = choice.mode === "key";
      const isLocalMode = choice.mode === "local";
      const isInstalledMode = choice.mode === "installed";

      setupFieldKey.classList.toggle("hidden", !isKeyMode);
      setupFieldLocal.classList.toggle("hidden", !isLocalMode || Boolean(choice.fromDiscovered));
      setupFieldModel.classList.toggle("hidden", isInstalledMode);

      setupGuide.innerHTML = "";
      if (isKeyMode) {
        keychainInlineNote.textContent = keychainNoteText();
        if (choice.importEnv) {
          setupKeyHint.textContent =
            "A key is already saved on this computer. Leave this blank to use it, or paste a different key.";
          setupKey.placeholder = "Leave blank to use the saved key";
        } else {
          setupKeyHint.textContent =
            "A secret key is a private password from your AI account that lets Evolutio send wishes for you.";
          setupKey.placeholder = "Paste your secret key here";
        }

        if (choice.keyUrl) {
          setupGuide.classList.remove("hidden");
          const p = document.createElement("p");
          p.textContent = choice.importEnv
            ? "You can test with the key already on this computer, or get a new key from your account page."
            : "Don't have a key yet? Open your provider's page, create a secret key, and paste it below.";
          const openBtn = document.createElement("button");
          openBtn.type = "button";
          openBtn.textContent = choice.keyUrlLabel || "Open account page";
          openBtn.addEventListener("click", () => openExternal(choice.keyUrl));
          setupGuide.append(p, openBtn);
        } else {
          setupGuide.classList.add("hidden");
        }
        setupModelHint.textContent =
          "Press Load models to see what your account offers, or type a model name.";
      } else if (isLocalMode) {
        setupGuide.classList.add("hidden");
        setupModelHint.textContent = choice.models && choice.models.length
          ? "Pick one of the models already ready on this computer."
          : "Once your local AI app is open, press Load models to see what is ready.";
        if (!choice.fromDiscovered) {
          setLocalAppChoice("ollama");
        }
      } else {
        // Installed app on this computer (e.g. Claude)
        setupGuide.classList.remove("hidden");
        const p = document.createElement("p");
        p.textContent =
          "Evolutio runs this app with its tools turned off, so it can only write replies and cannot touch your files or run programs. Make sure you are signed in to the app on this computer, then press Connect and test.";
        setupGuide.appendChild(p);
      }

      showStep("setup");
      if (isKeyMode && !choice.importEnv) {
        setupKey.focus();
      } else if (!isInstalledMode && !setupModel.value) {
        setupModel.focus();
      } else {
        setupSubmitBtn.focus();
      }
    }

    function setLocalAppChoice(appKey) {
      for (const btn of localAppBtns) {
        btn.setAttribute("aria-pressed", String(btn.dataset.localApp === appKey));
      }
      if (!currentChoice) return;
      if (appKey === "lmstudio") {
        currentChoice.baseUrl = "http://127.0.0.1:1234/v1";
        setupName.value = "LM Studio";
      } else {
        currentChoice.baseUrl = "http://127.0.0.1:11434/v1";
        setupName.value = "Ollama";
      }
    }

    for (const btn of localAppBtns) {
      btn.addEventListener("click", () => setLocalAppChoice(btn.dataset.localApp));
    }

    getOllamaBtn.addEventListener("click", () => openExternal("https://ollama.com/"));
    getLmStudioBtn.addEventListener("click", () => openExternal("https://lmstudio.ai/"));

    async function loadGuidedModels() {
      if (!currentChoice) return;
      clearFeedback(setupFeedback);
      setStatus("Checking available models...");
      try {
        const res = await api("/api/minds/models", {
          method: "POST",
          body: JSON.stringify({
            kind: currentChoice.kind,
            base_url: currentChoice.baseUrl || "",
            api_key: setupKey.value.trim(),
            import_env: currentChoice.importEnv || "",
          }),
        });
        const models = res.models || [];
        populateModelDatalist(setupModelOptions, setupModel, models);
        if (models.length > 0) {
          setStatus(`Found ${countOf(models.length, "model")} ready.`);
        } else {
          renderFeedback(setupFeedback, {
            isError: true,
            title: "No models were found yet.",
            next: currentChoice.mode === "local"
              ? "Download or load a model inside your local AI app, then press Check if it is running."
              : "Type the name of a model from your account, or check your secret key.",
          });
          setStatus("");
        }
      } catch (err) {
        setStatus("");
        renderFeedback(
          setupFeedback,
          { isError: true, ...describeConnectionFailure(err.message, currentChoice.mode) }
        );
      }
    }

    setupLoadModelsBtn.addEventListener("click", loadGuidedModels);
    checkLocalBtn.addEventListener("click", loadGuidedModels);

    async function testAndActivateMind(mindId, mindName, feedbackEl, retestBtn, mode) {
      const beforeList = await api("/api/minds").catch(() => ({ active: null }));
      const activeBefore = beforeList.active || null;
      renderFeedback(feedbackEl, {
        isError: false,
        title: `Testing ${mindName}...`,
        next: "Sending a short hello to make sure the connection works before returning to the game.",
      });
      try {
        const res = await api("/api/minds/test", {
          method: "POST",
          body: JSON.stringify({ id: mindId }),
        });
        const afterList = await api("/api/minds").catch(() => ({ active: activeBefore }));
        if ((afterList.active || null) === activeBefore) {
          await api("/api/minds/select", {
            method: "POST",
            body: JSON.stringify({ id: mindId }),
          });
        }
        retestBtn.classList.add("hidden");
        await loadMinds();

        const doneRes = await api("/api/done", { method: "POST", body: "{}" });
        const replySnippet = res.reply ? ` It answered: "${res.reply}"` : "";
        if (doneRes.returned) {
          renderFeedback(feedbackEl, {
            isError: false,
            title: `${mindName} is connected.${replySnippet}`,
            next: "Returning to your game now.",
          });
        } else {
          renderFeedback(feedbackEl, {
            isError: false,
            title: `${mindName} is connected.${replySnippet}`,
            next: "Switch back to your game tab — any waiting wish will start right away.",
          });
        }
        setStatus("");
        return true;
      } catch (err) {
        retestBtn.classList.remove("hidden");
        renderFeedback(
          feedbackEl,
          { isError: true, ...describeConnectionFailure(err.message, mode) }
        );
        setStatus("");
        return false;
      }
    }

    setupForm.addEventListener("submit", async (e) => {
      e.preventDefault();
      if (!currentChoice) return;
      clearFeedback(setupFeedback);

      const label = setupName.value.trim() || currentChoice.defaultName || currentChoice.title;
      const keyVal = setupKey.value.trim();
      const modelVal = setupModel.value.trim();

      if (currentChoice.mode === "key" && !keyVal && !currentChoice.importEnv && !draftMindId) {
        renderFeedback(setupFeedback, {
          isError: true,
          title: "Paste your secret access key first.",
          next: "Use the button above to open your provider's page, create a key, and paste it into the field.",
        });
        setupKey.focus();
        return;
      }

      if (currentChoice.mode !== "installed" && !modelVal) {
        renderFeedback(setupFeedback, {
          isError: true,
          title: "Pick a model before connecting.",
          next: "Press Load models to see what is available, or type a model name.",
        });
        setupModel.focus();
        return;
      }

      setupSubmitBtn.disabled = true;
      setupRetestBtn.disabled = true;
      try {
        if (!draftMindId) {
          const added = await api("/api/minds/add", {
            method: "POST",
            body: JSON.stringify({
              name: label,
              kind: currentChoice.kind,
              base_url: currentChoice.baseUrl || "",
              model: modelVal,
              command: currentChoice.command || "",
              args: currentChoice.args || [],
              api_key: keyVal,
              import_env: currentChoice.importEnv || "",
              defer_select: true,
            }),
          });
          draftMindId = added.mind.id;
        } else {
          await api("/api/minds/update", {
            method: "POST",
            body: JSON.stringify({
              id: draftMindId,
              name: label,
              base_url: currentChoice.baseUrl || "",
              model: modelVal,
              api_key: keyVal || undefined,
            }),
          });
        }
        const connected = await testAndActivateMind(
          draftMindId,
          label,
          setupFeedback,
          setupRetestBtn,
          currentChoice.mode
        );
        // Until it works, the key stays in its field for Load models and Test again.
        if (connected) setupKey.value = "";
      } catch (err) {
        renderFeedback(
          setupFeedback,
          { isError: true, ...describeConnectionFailure(err.message, currentChoice.mode) }
        );
      } finally {
        setupSubmitBtn.disabled = false;
        setupRetestBtn.disabled = false;
      }
    });

    // Tests what the form says now, not what was saved before the player corrected it.
    setupRetestBtn.addEventListener("click", () => setupForm.requestSubmit(setupSubmitBtn));

    setupBackBtn.addEventListener("click", async () => {
      if (draftMindId) {
        try {
          await api("/api/minds/remove", {
            method: "POST",
            body: JSON.stringify({ id: draftMindId }),
          });
        } catch {}
        draftMindId = null;
        await loadMinds();
      }
      showStep("choose");
    });

    // Expert "Other (advanced)" path
    const otherDefaultUrls = {
      anthropic: "https://api.anthropic.com",
      gemini: "https://generativelanguage.googleapis.com",
      openai: "https://api.openai.com/v1",
      command: "",
    };

    function selectOtherKind(kind) {
      // A key typed for one service must not be sent to another.
      if (otherKind.value !== kind) otherKey.value = "";
      otherKind.value = kind;
      for (const btn of otherKindBtns) {
        btn.setAttribute("aria-pressed", String(btn.dataset.kindChoice === kind));
      }
      const isCmd = kind === "command";
      otherFieldUrl.classList.toggle("hidden", isCmd);
      otherFieldKey.classList.toggle("hidden", isCmd);
      otherFieldModel.classList.toggle("hidden", isCmd);
      otherFieldCommand.classList.toggle("hidden", !isCmd);
      otherFieldArgs.classList.toggle("hidden", !isCmd);
      otherKeychainNote.textContent = keychainNoteText();
      if (!isCmd) {
        otherUrl.value = otherDefaultUrls[kind] || "";
      }
    }

    for (const btn of otherKindBtns) {
      btn.addEventListener("click", () => selectOtherKind(btn.dataset.kindChoice));
    }

    openOtherBtn.addEventListener("click", () => {
      otherDraftMindId = null;
      clearFeedback(otherFeedback);
      otherRetestBtn.classList.add("hidden");
      otherKey.value = "";
      selectOtherKind("openai");
      showStep("other");
      otherName.focus();
    });

    otherBackBtn.addEventListener("click", async () => {
      if (otherDraftMindId) {
        try {
          await api("/api/minds/remove", {
            method: "POST",
            body: JSON.stringify({ id: otherDraftMindId }),
          });
        } catch {}
        otherDraftMindId = null;
        await loadMinds();
      }
      showStep("choose");
    });

    otherLoadModelsBtn.addEventListener("click", async () => {
      clearFeedback(otherFeedback);
      setStatus("Loading models from endpoint...");
      try {
        const res = await api("/api/minds/models", {
          method: "POST",
          body: JSON.stringify({
            kind: otherKind.value,
            base_url: otherUrl.value.trim(),
            api_key: otherKey.value.trim(),
          }),
        });
        populateModelDatalist(otherModelOptions, otherModel, res.models || []);
        setStatus(`Found ${countOf((res.models || []).length, "model")}.`);
      } catch (err) {
        setStatus("");
        renderFeedback(
          otherFeedback,
          { isError: true, ...describeConnectionFailure(err.message, "other") }
        );
      }
    });

    otherForm.addEventListener("submit", async (e) => {
      e.preventDefault();
      clearFeedback(otherFeedback);
      const kind = otherKind.value;
      const label = otherName.value.trim();
      const args = parseArgsLines(otherArgs.value);
      otherSubmitBtn.disabled = true;
      otherRetestBtn.disabled = true;
      try {
        if (!otherDraftMindId) {
          const added = await api("/api/minds/add", {
            method: "POST",
            body: JSON.stringify({
              name: label,
              kind,
              base_url: otherUrl.value.trim(),
              model: otherModel.value.trim(),
              command: otherCommand.value.trim(),
              args,
              api_key: otherKey.value.trim(),
              defer_select: true,
            }),
          });
          otherDraftMindId = added.mind.id;
        } else {
          await api("/api/minds/update", {
            method: "POST",
            body: JSON.stringify({
              id: otherDraftMindId,
              name: label,
              kind,
              base_url: otherUrl.value.trim(),
              model: otherModel.value.trim(),
              command: otherCommand.value.trim(),
              args,
              api_key: otherKey.value.trim() || undefined,
            }),
          });
        }
        const connected = await testAndActivateMind(
          otherDraftMindId,
          label,
          otherFeedback,
          otherRetestBtn,
          kind === "command" ? "installed" : "other"
        );
        if (connected) otherKey.value = "";
      } catch (err) {
        renderFeedback(
          otherFeedback,
          { isError: true, ...describeConnectionFailure(err.message, "other") }
        );
      } finally {
        otherSubmitBtn.disabled = false;
        otherRetestBtn.disabled = false;
      }
    });

    otherRetestBtn.addEventListener("click", () => otherForm.requestSubmit(otherSubmitBtn));

    async function loadMinds() {
      const data = await api("/api/minds");
      secretBackend = data.secretBackend || "keychain";
      keychainInlineNote.textContent = keychainNoteText();
      otherKeychainNote.textContent = keychainNoteText();

      listEl.innerHTML = "";
      if (!data.minds || data.minds.length === 0) {
        connectedSection.classList.add("hidden");
        return;
      }
      connectedSection.classList.remove("hidden");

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
        meta.textContent = describeConnectedMind(mind);
        main.append(title, meta);

        const actions = document.createElement("div");
        actions.className = "row-actions";

        if (data.active !== mind.id) {
          const useBtn = document.createElement("button");
          useBtn.type = "button";
          useBtn.className = "primary";
          useBtn.textContent = "Use this AI";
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
            const info = describeConnectionFailure(err.message, "key");
            setStatus(`${info.title} ${info.next}`, true);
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
      try {
        const res = await api("/api/minds/discover");
        discoveredEl.innerHTML = "";
        if (!res.found || res.found.length === 0) {
          foundSection.classList.add("hidden");
          return;
        }
        foundSection.classList.remove("hidden");
        for (const item of res.found) {
          let cost = "";
          let detail = "";
          let mode = "key";
          let keyUrl = "";
          let keyUrlLabel = "";
          if (item.source === "local") {
            mode = "local";
            cost = "Free and private on your computer";
            detail = item.models && item.models.length
              ? `Running on this computer with ${countOf(item.models.length, "model")} ready. No account or key needed.`
              : "Running on this computer. No account or key needed.";
          } else if (item.source === "command") {
            mode = "installed";
            cost = "Uses your existing account on this computer";
            detail =
              "Already installed here; no separate key needed. Tools are turned off so it only writes replies for Evolutio.";
          } else {
            mode = "key";
            cost = "Pay as you go through your account";
            detail = "A secret key is already saved on this computer. Pick a model and test.";
            if (item.kind === "anthropic") {
              keyUrl = "https://console.anthropic.com/";
              keyUrlLabel = "Open Anthropic account";
            } else if (item.kind === "gemini") {
              keyUrl = "https://aistudio.google.com/";
              keyUrlLabel = "Open Google AI Studio";
            } else if ((item.base_url || "").includes("openrouter")) {
              keyUrl = "https://openrouter.ai/";
              keyUrlLabel = "Open OpenRouter account";
            } else {
              keyUrl = "https://platform.openai.com/";
              keyUrlLabel = "Open OpenAI account";
            }
          }

          const shortName = item.label.replace(/\s*\(.*\)$/, "").trim() || item.label;
          discoveredEl.appendChild(
            renderChoiceButton({
              title: item.label,
              cost,
              detail,
              testId: `found-${shortName.toLowerCase().replace(/[^a-z0-9]+/g, "-")}`,
              onClick: () =>
                openGuidedSetup({
                  title: item.label,
                  defaultName: shortName,
                  cost,
                  detail,
                  mode,
                  kind: item.kind,
                  baseUrl: item.base_url || "",
                  command: item.command || "",
                  args: item.args || [],
                  importEnv: item.env_var || "",
                  models: item.models || [],
                  keyUrl,
                  keyUrlLabel,
                  fromDiscovered: true,
                }),
            })
          );
        }
      } catch (err) {
        foundSection.classList.add("hidden");
        setStatus(err.message, true);
      }
    }

    discoverBtn.addEventListener("click", () => {
      setStatus("Looking on this computer...");
      runDiscovery().then(() => setStatus(""));
    });

    renderMainServices();
    showStep("choose");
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

  function formatVersionMaker(by) {
    const clean = String(by || "").trim();
    if (!clean || clean === "first") return "Starting cell";
    if (clean === "hand") return "Edited by hand";
    if (clean === "seed") return "Grown from a shared seed";
    return `Shaped by ${clean}`;
  }

  function formatAge(ageSecs) {
    const s = Math.max(0, Math.floor(Number(ageSecs) || 0));
    if (s < 60) return "Just now";
    if (s < 3600) {
      const m = Math.round(s / 60);
      return m === 1 ? "1 minute ago" : `${m} minutes ago`;
    }
    if (s < 86400) {
      const h = Math.round(s / 3600);
      return h === 1 ? "1 hour ago" : `${h} hours ago`;
    }
    const d = Math.round(s / 86400);
    return d === 1 ? "1 day ago" : `${d} days ago`;
  }

  function formatMomentKind(kind) {
    if (kind === "birth") return "Saved before a new version";
    if (kind === "replaced") return "Moment replaced during recovery";
    return "World checkpoint";
  }

  function initRecovery() {
    const listEl = document.getElementById("lives-list");
    const momentsEl = document.getElementById("moments-list");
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
      }

      for (const life of visible) {
        const li = document.createElement("li");
        li.className = "row";

        const leading = document.createElement("div");
        leading.className = "row-leading";

        const portraitSlot = document.createElement("span");
        portraitSlot.className = "life-portrait-empty";
        portraitSlot.setAttribute("aria-hidden", "true");
        leading.appendChild(portraitSlot);

        if (life.hasPortrait) {
          api(`/api/recovery/portrait/${encodeURIComponent(life.id)}`)
            .then((res) => {
              if (!res || !res.dataUrl) return;
              const img = document.createElement("img");
              img.className = "life-portrait";
              img.alt = `Portrait of ${life.title || "version"}`;
              img.src = res.dataUrl;
              portraitSlot.replaceWith(img);
            })
            .catch(() => {});
        }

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
        const parts = [];
        parts.push(formatVersionMaker(life.by));
        if (life.wish) parts.push(`Wish: "${life.wish}"`);
        if (life.note) parts.push(life.note);
        meta.textContent = parts.join(" — ");
        main.append(title, meta);
        leading.appendChild(main);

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

        li.append(leading, actions);
        listEl.appendChild(li);
      }

      if (momentsEl) {
        momentsEl.innerHTML = "";
        const moments = data.moments || [];
        if (moments.length === 0) {
          const li = document.createElement("li");
          li.className = "note";
          li.textContent = "No earlier world moments saved yet.";
          momentsEl.appendChild(li);
        } else {
          for (const mom of moments) {
            const li = document.createElement("li");
            li.className = "row";

            const main = document.createElement("div");
            main.className = "row-main";
            const title = document.createElement("div");
            title.className = "row-title";
            title.textContent = `${formatMomentKind(mom.kind)} — ${formatAge(mom.ageSecs)}`;
            const meta = document.createElement("div");
            meta.className = "row-meta";
            const kb = Math.max(1, Math.round((mom.sizeBytes || 0) / 1024));
            meta.textContent = `${mom.lifeTitle || "World"} (${kb} KB)`;
            main.append(title, meta);

            const actions = document.createElement("div");
            actions.className = "row-actions";
            const btn = document.createElement("button");
            btn.type = "button";
            btn.textContent = "Bring back this moment";
            btn.addEventListener("click", async () => {
              btn.disabled = true;
              try {
                await api("/api/recovery/restore-moment", {
                  method: "POST",
                  body: JSON.stringify({ moment: mom.id }),
                });
                setStatus("Brought back that moment. The moment it replaced was kept in this list.");
                await loadLives();
              } catch (err) {
                setStatus(err.message, true);
              } finally {
                btn.disabled = false;
              }
            });
            actions.appendChild(btn);

            li.append(main, actions);
            momentsEl.appendChild(li);
          }
        }
      }
    }

    showAllEl.addEventListener("change", loadLives);
    loadLives().catch((err) => setStatus(err.message, true));
  }

  function initCore() {
    const fallbackSection = document.getElementById("core-fallback-section");
    const fallbackText = document.getElementById("core-fallback-text");
    const upgradeSection = document.getElementById("core-upgrade-section");
    const upgradeText = document.getElementById("core-upgrade-text");
    const upgradeSwitchBtn = document.getElementById("core-upgrade-switch-btn");
    const upgradeKeepBtn = document.getElementById("core-upgrade-keep-btn");
    const pendingSection = document.getElementById("core-pending-section");
    const pendingBox = document.getElementById("core-pending-box");
    const allowBtn = document.getElementById("core-allow-btn");
    const declineBtn = document.getElementById("core-decline-btn");
    const activeNote = document.getElementById("core-active-note");
    const revertBtn = document.getElementById("core-revert-btn");
    const restoreRevertedBtn = document.getElementById("core-restore-reverted-btn");
    const capsNote = document.getElementById("core-caps-note");
    const tcNote = document.getElementById("core-toolchain-note");
    const installTcBtn = document.getElementById("core-install-tc-btn");

    let currentPendingId = "";
    let currentRevertedCore = "";
    let allowDelayTimer = null;

    function armAllowDelay(buildId) {
      if (allowDelayTimer) {
        clearTimeout(allowDelayTimer);
        allowDelayTimer = null;
      }
      allowBtn.disabled = true;
      allowBtn.textContent = "Allow this rebuild (please review...)";
      allowDelayTimer = setTimeout(() => {
        allowDelayTimer = null;
        if (currentPendingId === buildId) {
          allowBtn.disabled = false;
          allowBtn.textContent = "Allow this rebuild";
        }
      }, 1500);
    }

    async function refresh() {
      const data = await api("/api/core");

      if (data.fallbackNotice && fallbackSection && fallbackText) {
        fallbackText.textContent = data.fallbackNotice;
        fallbackSection.classList.remove("hidden");
      } else if (fallbackSection) {
        fallbackSection.classList.add("hidden");
      }

      if (data.upgradeNotice && upgradeSection) {
        const nv = data.upgradeNotice.newVersion || "the new release";
        upgradeText.textContent = `Evolutio ${nv} is installed with its own core updates. Your custom core is still running so your changes are kept. You can switch to Evolutio ${nv}'s core now, or keep your custom core.`;
        upgradeSwitchBtn.textContent = `Switch to Evolutio ${nv}'s core`;
        upgradeSection.classList.remove("hidden");
      } else if (upgradeSection) {
        upgradeSection.classList.add("hidden");
      }

      if (data.activeCore) {
        activeNote.textContent = `Running a rebuilt core (${data.activeCore}). The original built-in core is untouched and ready if you ever want to switch back.`;
        revertBtn.classList.remove("hidden");
      } else {
        activeNote.textContent = "Running the installed built-in core.";
        revertBtn.classList.add("hidden");
      }

      if (data.revertedCore && restoreRevertedBtn) {
        currentRevertedCore = data.revertedCore;
        restoreRevertedBtn.textContent = `Switch back to my rebuilt core (${data.revertedCore})`;
        restoreRevertedBtn.classList.remove("hidden");
      } else if (restoreRevertedBtn) {
        currentRevertedCore = "";
        restoreRevertedBtn.classList.add("hidden");
      }

      if (capsNote && data.capabilities && data.capabilities.playerSummary) {
        capsNote.textContent = data.capabilities.playerSummary;
      }

      const tc = data.toolchain || {};
      if (tc.available && tc.has_wasm_target) {
        tcNote.textContent =
          tc.source === "private"
            ? "Using Evolutio's private Rust toolchain (with WebAssembly support ready)."
            : "Found a Rust compiler on this computer with WebAssembly support ready.";
        installTcBtn.classList.add("hidden");
      } else if (tc.available) {
        tcNote.textContent =
          "Found a Rust compiler, but it is missing the WebAssembly target needed to rebuild the simulation engine. You can download a private toolchain into Evolutio's folder without changing your system.";
        installTcBtn.classList.remove("hidden");
      } else {
        tcNote.textContent =
          "No Rust compiler was found on this computer. You can download a private toolchain into Evolutio's folder without changing your system.";
        installTcBtn.classList.remove("hidden");
      }

      if (data.pendingBuild) {
        const isNewRequest = currentPendingId !== data.pendingBuild.id;
        currentPendingId = data.pendingBuild.id;
        pendingSection.classList.remove("hidden");
        pendingBox.innerHTML = "";
        if (data.pendingBuild.queued_count > 1) {
          const qp = document.createElement("p");
          qp.className = "note";
          qp.textContent = `Request 1 of ${data.pendingBuild.queued_count} waiting for your decision.`;
          pendingBox.appendChild(qp);
        }
        const p = document.createElement("p");
        p.textContent = data.pendingBuild.summary;
        pendingBox.appendChild(p);
        if (Array.isArray(data.pendingBuild.warnings) && data.pendingBuild.warnings.length > 0) {
          const warnBox = document.createElement("div");
          warnBox.className = "feedback";
          for (const w of data.pendingBuild.warnings) {
            const wp = document.createElement("p");
            wp.textContent = w;
            warnBox.appendChild(wp);
          }
          pendingBox.appendChild(warnBox);
        }
        if (Array.isArray(data.pendingBuild.files) && data.pendingBuild.files.length > 0) {
          const det = document.createElement("details");
          if (Array.isArray(data.pendingBuild.warnings) && data.pendingBuild.warnings.length > 0) {
            det.open = true;
          }
          const sum = document.createElement("summary");
          sum.textContent = `Changed files (${data.pendingBuild.files.length})`;
          det.appendChild(sum);
          const ul = document.createElement("ul");
          for (const f of data.pendingBuild.files) {
            const li = document.createElement("li");
            li.textContent = f;
            ul.appendChild(li);
          }
          det.appendChild(ul);
          pendingBox.appendChild(det);
        }
        if (isNewRequest) {
          armAllowDelay(data.pendingBuild.id);
        }
      } else {
        currentPendingId = "";
        if (allowDelayTimer) {
          clearTimeout(allowDelayTimer);
          allowDelayTimer = null;
        }
        allowBtn.disabled = false;
        allowBtn.textContent = "Allow this rebuild";
        pendingSection.classList.add("hidden");
      }
    }

    async function decide(allow) {
      if (!currentPendingId) return;
      allowBtn.disabled = true;
      declineBtn.disabled = true;
      try {
        await api("/api/core/decide", {
          method: "POST",
          body: JSON.stringify({ id: currentPendingId, allow }),
        });
        setStatus(
          allow
            ? "Permission granted. Rebuilding now..."
            : "Declined. Your core was left unchanged."
        );
        await refresh();
      } catch (err) {
        setStatus(err.message, true);
      } finally {
        allowBtn.disabled = false;
        declineBtn.disabled = false;
      }
    }

    allowBtn.addEventListener("click", () => decide(true));
    declineBtn.addEventListener("click", () => decide(false));

    if (restoreRevertedBtn) {
      restoreRevertedBtn.addEventListener("click", async () => {
        if (!currentRevertedCore) return;
        restoreRevertedBtn.disabled = true;
        setStatus("Switching back to your rebuilt core...");
        try {
          await api("/api/core/activate", {
            method: "POST",
            body: JSON.stringify({ coreId: currentRevertedCore }),
          });
          setStatus("Switched back to your rebuilt core. Evolutio is restarting now.");
        } catch (err) {
          setStatus(err.message, true);
          restoreRevertedBtn.disabled = false;
        }
      });
    }

    installTcBtn.addEventListener("click", async () => {
      installTcBtn.disabled = true;
      setStatus("Downloading a private Rust toolchain into Evolutio's folder. This can take a minute...");
      try {
        await api("/api/core/install-toolchain", { method: "POST", body: "{}" });
        setStatus("Private Rust toolchain installed.");
        await refresh();
      } catch (err) {
        setStatus(err.message, true);
      } finally {
        installTcBtn.disabled = false;
      }
    });

    revertBtn.addEventListener("click", async () => {
      revertBtn.disabled = true;
      try {
        const res = await api("/api/core/revert", { method: "POST", body: "{}" });
        setStatus(
          res.relaunching
            ? "Switching back to the built-in core now..."
            : "Switched back to the built-in core."
        );
        await refresh();
      } catch (err) {
        setStatus(err.message, true);
      } finally {
        revertBtn.disabled = false;
      }
    });

    if (upgradeSwitchBtn) {
      upgradeSwitchBtn.addEventListener("click", () => revertBtn.click());
    }
    if (upgradeKeepBtn) {
      upgradeKeepBtn.addEventListener("click", async () => {
        upgradeKeepBtn.disabled = true;
        try {
          await api("/api/core/dismiss-upgrade", { method: "POST", body: "{}" });
          setStatus("Keeping your custom core. You can switch to the built-in core here any time.");
          await refresh();
        } catch (err) {
          setStatus(err.message, true);
        } finally {
          upgradeKeepBtn.disabled = false;
        }
      });
    }

    refresh().catch((err) => setStatus(err.message, true));
  }

  function initSeeds() {
    const infoEl = document.getElementById("seed-current-info");
    const includeWorldEl = document.getElementById("seed-include-world");
    const includeMemoryEl = document.getElementById("seed-include-memory");
    const exportBtn = document.getElementById("seed-export-btn");
    const fileInput = document.getElementById("seed-file");
    const inspectSection = document.getElementById("seed-inspect-section");
    const inspectTitle = document.getElementById("seed-inspect-title");
    const inspectNote = document.getElementById("seed-inspect-note");
    const inspectMeta = document.getElementById("seed-inspect-meta");
    const coreWarning = document.getElementById("seed-core-warning");
    const coreFilesList = document.getElementById("seed-core-files");
    const allowCoreEl = document.getElementById("seed-allow-core");
    const mindWarning = document.getElementById("seed-mind-warning");
    const mindFilesList = document.getElementById("seed-mind-files");
    const allowMindEl = document.getElementById("seed-allow-mind-guides");
    const memoryNoteEl = document.getElementById("seed-memory-note");
    const growBtn = document.getElementById("seed-grow-btn");

    let pendingBytes = null;

    async function loadExportInfo() {
      const info = await api("/api/seeds/info");
      const parts = [`Current version: "${info.title || "Untitled"}"`];
      if (info.worldTooLargeForExport) {
        const mb = Math.round((info.worldSizeBytes || 0) / (1024 * 1024));
        parts.push(`living world is ${mb} MiB (over the 32 MiB seed limit and will be left out)`);
      } else {
        parts.push(info.hasWorldSave ? "has a living world save" : "no world save yet");
      }
      if (info.coreChangedFiles && info.coreChangedFiles.length > 0) {
        parts.push(`${info.coreChangedFiles.length} changed core file(s)`);
      }
      infoEl.textContent = parts.join(" — ") + ".";
      includeWorldEl.checked = Boolean(info.hasWorldSave && !info.worldTooLargeForExport);
      includeMemoryEl.checked = false;
    }

    exportBtn.addEventListener("click", async () => {
      exportBtn.disabled = true;
      setStatus("Packing your seed...");
      try {
        const res = await fetch("/api/seeds/export", {
          method: "POST",
          credentials: "omit",
          headers: {
            "content-type": "application/json",
            "x-evolutio-keeper": keeperToken(),
          },
          body: JSON.stringify({
            includeWorld: Boolean(includeWorldEl.checked),
            includePlayerMemory: Boolean(includeMemoryEl.checked),
          }),
        });
        if (!res.ok) {
          const errData = await res.json().catch(() => ({}));
          throw new Error(errData.error || `Export failed (${res.status})`);
        }
        const worldOmitted = res.headers.get("x-evolutio-seed-world-omitted") || "";
        // In its own window Evolutio has already written the file and says where.
        if ((res.headers.get("content-type") || "").includes("json")) {
          const { saved, folder } = await res.json();
          setStatus(`Saved ${saved} in your ${folder}. ${worldOmitted}`.trim());
          return;
        }
        const filename = res.headers.get("x-evolutio-seed-filename") || "evolutio-seed.evolutio";
        const blob = await res.blob();
        const url = URL.createObjectURL(blob);
        const a = document.createElement("a");
        a.href = url;
        a.download = filename;
        document.body.appendChild(a);
        a.click();
        a.remove();
        setTimeout(() => URL.revokeObjectURL(url), 1000);
        setStatus(
          worldOmitted
            ? `Exported ${filename}. ${worldOmitted}`
            : `Exported ${filename}.`
        );
      } catch (err) {
        setStatus(err.message, true);
      } finally {
        exportBtn.disabled = false;
      }
    });

    fileInput.addEventListener("change", async () => {
      const file = fileInput.files && fileInput.files[0];
      pendingBytes = null;
      inspectSection.classList.add("hidden");
      coreWarning.classList.add("hidden");
      allowCoreEl.checked = false;
      if (mindWarning) mindWarning.classList.add("hidden");
      if (allowMindEl) allowMindEl.checked = false;
      if (memoryNoteEl) memoryNoteEl.classList.add("hidden");
      if (!file) return;

      setStatus("Inspecting seed safely...");
      try {
        const bytes = await file.arrayBuffer();
        const res = await fetch("/api/seeds/inspect", {
          method: "POST",
          credentials: "omit",
          headers: {
            "content-type": "application/octet-stream",
            "x-evolutio-keeper": keeperToken(),
          },
          body: bytes,
        });
        const data = await res.json().catch(() => ({}));
        if (!res.ok) {
          throw new Error(data.error || `Inspection failed (${res.status})`);
        }
        pendingBytes = bytes;
        inspectTitle.textContent = data.title || "Shared seed";
        inspectNote.textContent = data.note || "";
        const kb = Math.max(1, Math.round((data.totalBytes || 0) / 1024));
        const bits = [`${data.fileCount} files (${kb} KB)`];
        bits.push(data.includesWorld ? "includes a living world" : "starts from a fresh cell");
        if (data.appVersion) bits.push(`Evolutio ${data.appVersion}`);
        inspectMeta.textContent = bits.join(" — ");

        coreFilesList.innerHTML = "";
        if (data.includesCoreChanges && Array.isArray(data.coreChangedFiles) && data.coreChangedFiles.length > 0) {
          for (const f of data.coreChangedFiles) {
            const li = document.createElement("li");
            li.textContent = f;
            coreFilesList.appendChild(li);
          }
          allowCoreEl.checked = false;
          coreWarning.classList.remove("hidden");
        } else {
          coreWarning.classList.add("hidden");
        }

        if (mindWarning && mindFilesList && allowMindEl) {
          mindFilesList.innerHTML = "";
          if (data.includesMindGuides && Array.isArray(data.mindGuideFiles) && data.mindGuideFiles.length > 0) {
            for (const f of data.mindGuideFiles) {
              const li = document.createElement("li");
              li.textContent = f;
              mindFilesList.appendChild(li);
            }
            allowMindEl.checked = false;
            mindWarning.classList.remove("hidden");
          } else {
            mindWarning.classList.add("hidden");
          }
        }

        if (memoryNoteEl) {
          if (data.includesPlayerMemory) {
            memoryNoteEl.textContent =
              "Personal notes (memory/player.md) inside this seed are always left out automatically.";
            memoryNoteEl.classList.remove("hidden");
          } else {
            memoryNoteEl.classList.add("hidden");
          }
        }

        inspectSection.classList.remove("hidden");
        setStatus("Seed inspected cleanly. Review the details below before growing it.");
      } catch (err) {
        setStatus(err.message, true);
      }
    });

    growBtn.addEventListener("click", async () => {
      if (!pendingBytes) return;
      growBtn.disabled = true;
      setStatus("Growing seed as a new tree...");
      try {
        const allowCore = allowCoreEl.checked ? "true" : "false";
        const allowMind = allowMindEl && allowMindEl.checked ? "true" : "false";
        const res = await fetch(
          `/api/seeds/grow?allowCoreCode=${allowCore}&allowMindGuides=${allowMind}`,
          {
            method: "POST",
            credentials: "omit",
            headers: {
              "content-type": "application/octet-stream",
              "x-evolutio-keeper": keeperToken(),
            },
            body: pendingBytes,
          }
        );
        const data = await res.json().catch(() => ({}));
        if (!res.ok) {
          throw new Error(data.error || `Could not grow seed (${res.status})`);
        }
        const notes = [];
        if (data.coreCodeStripped) notes.push("Foreign core files were left out.");
        else if (data.coreCodeIncluded) notes.push("Core files were kept in the tree without compiling them.");
        if (data.mindGuidesStripped) notes.push("Evolutio's built-in AI guides were kept.");
        const extra = notes.length ? " " + notes.join(" ") : "";
        setStatus(`Grew "${data.title}" as a new tree. Your own game is untouched in Recovery.${extra}`);
        pendingBytes = null;
        fileInput.value = "";
        inspectSection.classList.add("hidden");
        await loadExportInfo();
      } catch (err) {
        setStatus(err.message, true);
      } finally {
        growBtn.disabled = false;
      }
    });

    loadExportInfo().catch((err) => setStatus(err.message, true));
  }
})();
