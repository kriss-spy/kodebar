.pragma library

const PROVIDERS = [
    { id: "fish_audio", title: qsTr("Fish Audio"), compactTitle: qsTr("Fish"), icon: "../images/provider-fish.svg", setup: qsTr("Run kodebar login fish-audio to connect subscription credits") },
    { id: "x_premium", title: qsTr("X Premium"), compactTitle: qsTr("X"), icon: "../images/provider-x.svg", setup: qsTr("Sign in with grok login to see your shared subscription") },
    { id: "antigravity", title: qsTr("Antigravity"), compactTitle: qsTr("Antigravity"), icon: "../images/provider-antigravity.svg", setup: qsTr("Sign in with agy to see Antigravity quota") },
    { id: "opencode_go", title: qsTr("OpenCode Go"), compactTitle: qsTr("Go"), icon: "../images/provider-opencode-go.svg", setup: qsTr("Connect your OpenCode account to see Go plan limits") },
    { id: "opencode_zen", title: qsTr("OpenCode Zen"), compactTitle: qsTr("Zen"), icon: "../images/provider-opencode.svg", setup: qsTr("Configure optional OpenCode Zen credentials") },
    { id: "chatgpt", title: qsTr("ChatGPT"), compactTitle: qsTr("ChatGPT"), icon: "../images/provider-chatgpt.svg", setup: qsTr("Connect your ChatGPT account to see Codex plan limits") },
];

// Only fixed commands can reach the executable data source.
const ACCOUNT_COMMANDS = {
    antigravity: { login: "agy login", logout: "agy logout", name: "agy" },
    chatgpt: { login: "codex login", logout: "codex logout", name: "Codex" },
    x_premium: { login: "grok login", logout: "grok logout", name: "Grok" },
    fish_audio: { login: "kodebar login fish-audio", logout: "kodebar logout fish-audio", name: "Fish Audio" },
    opencode_go: { login: "kodebar login opencode", logout: "opencode auth logout", name: "OpenCode" },
};

function accountCommand(providerId, logout) {
    const account = ACCOUNT_COMMANDS[providerId];
    if (!account || !account.login || !account.logout)
        return "";
    // Use the interactive shell so tools installed via nvm and user PATH are available.
    const command = logout ? account.logout : account.login;
    return "konsole --separate -e \"$SHELL\" -ic 'command " + command
        + " && command kodebar poll --account-changed " + providerId + "'";
}

function logoutConfirmation(providerId) {
    const account = ACCOUNT_COMMANDS[providerId];
    return account ? qsTr("Log out of %1?").replace("%1", account.name) : "";
}

function providerDefinition(providerId) {
    return PROVIDERS.find(function(provider) {
        return provider.id === providerId;
    });
}

function providerCompactTitle(providerId) {
    const definition = providerDefinition(providerId);
    return definition ? definition.compactTitle : providerId;
}

function iconSource(providerId) {
    const definition = providerDefinition(providerId);
    return definition ? definition.icon : "view-statistics";
}

function countdown(resetTime, nowMs) {
    if (!resetTime)
        return qsTr("No reset time");

    const resetMs = Date.parse(resetTime);
    if (!isFinite(resetMs))
        return qsTr("No reset time");
    const remainingSec = Math.max(0, Math.ceil((resetMs - nowMs) / 1000));
    if (remainingSec === 0)
        return qsTr("Reset due");
    if (remainingSec < 60)
        return qsTr("Resets in %1s").replace("%1", remainingSec);
    if (remainingSec < 3600)
        return qsTr("Resets in %1m").replace("%1", Math.ceil(remainingSec / 60));
    if (remainingSec < 86400)
        return qsTr("Resets in %1h").replace("%1", Math.ceil(remainingSec / 3600));
    return qsTr("Resets in %1d").replace("%1", Math.ceil(remainingSec / 86400));
}

function ageText(timestamp, nowMs) {
    if (!timestamp)
        return qsTr("Never");
    const updatedMs = Date.parse(timestamp);
    if (!isFinite(updatedMs))
        return qsTr("Never");
    const elapsedSec = Math.max(0, Math.floor((nowMs - updatedMs) / 1000));
    if (elapsedSec < 60)
        return qsTr("Just now");
    if (elapsedSec < 3600)
        return qsTr("%1m ago").replace("%1", Math.floor(elapsedSec / 60));
    if (elapsedSec < 86400)
        return qsTr("%1h ago").replace("%1", Math.floor(elapsedSec / 3600));
    return qsTr("%1d ago").replace("%1", Math.floor(elapsedSec / 86400));
}

function goRows(provider, nowMs) {
    const windows = provider.windows || {};
    return [
        { key: "rolling", label: qsTr("Rolling 5 hours") },
        { key: "weekly", label: qsTr("Weekly") },
        { key: "monthly", label: qsTr("Monthly") },
    ].filter(function(definition) {
        const window = windows[definition.key];
        return window && typeof window.usagePercent === "number" && isFinite(window.usagePercent);
    }).map(function(definition) {
        const window = windows[definition.key];
        return {
            label: definition.label,
            usagePercent: Number(window.usagePercent) || 0,
            resetText: countdown(window.resetAt, nowMs),
            statusText: window.status === "rate-limited" ? qsTr("Rate limited") : "",
        };
    });
}

function quotaWindowLabel(window, fallback) {
    const duration = Number(window && window.windowDurationSec);
    if (!isFinite(duration) || duration <= 0)
        return fallback;
    if (duration <= 86400)
        return qsTr("Session");
    if (duration <= 8 * 86400)
        return qsTr("Weekly");
    if (duration <= 32 * 86400)
        return qsTr("Monthly");
    return fallback;
}

function planName(planType) {
    switch (String(planType || "").toLowerCase()) {
    case "free": return qsTr("Free plan");
    case "plus": return qsTr("Plus plan");
    case "pro": return qsTr("Pro plan");
    case "team": return qsTr("Team plan");
    case "business": return qsTr("Business plan");
    case "enterprise": return qsTr("Enterprise plan");
    default: return qsTr("Subscription plan");
    }
}

function isAuthenticationError(error) {
    const message = String(error || "").toLowerCase();
    return message.includes("auth")
        || message.includes("login")
        || message.includes("credential")
        || message.includes("token")
        || message.includes("401")
        || message.includes("403");
}

function errorText(error) {
    return isAuthenticationError(error)
        ? qsTr("Sign-in expired. Reconnect to resume updates.")
        : String(error || "");
}

function chatGptRows(provider, nowMs) {
    const limits = provider.limits || {};
    const keys = Object.keys(limits).sort(function(left, right) {
        if (left === "codex") return -1;
        if (right === "codex") return 1;
        return left.localeCompare(right);
    });
    const rows = [];
    keys.forEach(function(key) {
        const limit = limits[key] || {};
        const limitLabel = key === "codex" ? qsTr("Codex") : (limit.limitName || key);
        [
            { key: "primary", label: qsTr("Primary") },
            { key: "secondary", label: qsTr("Secondary") },
        ].forEach(function(definition) {
            const window = limit[definition.key];
            if (!window || typeof window.usagePercent !== "number" || !isFinite(window.usagePercent))
                return;
            const windowLabel = quotaWindowLabel(window, definition.label);
            rows.push({
                label: key === "codex"
                    ? windowLabel
                    : qsTr("%1 · %2").replace("%1", limitLabel).replace("%2", windowLabel),
                usagePercent: Number(window.usagePercent) || 0,
                resetText: countdown(window.resetAt, nowMs),
                statusText: "",
            });
        });
    });
    return rows;
}

function antigravityRows(provider, nowMs) {
    const rows = [];
    (provider.quotaGroups || []).forEach(function(group) {
        Object.keys(group.windows || {}).forEach(function(key) {
            const window = group.windows[key];
            if (typeof window.usagePercent !== "number" || !isFinite(window.usagePercent))
                return;
            rows.push({
                label: qsTr("%1 · %2").replace("%1", group.label).replace("%2",
                    key.endsWith("-5h") ? qsTr("Session")
                    : key.endsWith("-weekly") ? qsTr("Weekly") : window.label),
                usagePercent: window.usagePercent,
                resetText: countdown(window.resetAt, nowMs),
                statusText: "",
            });
        });
    });
    return rows;
}

function fishAudioRows(provider, nowMs) {
    // Published standard monthly allowances, not an account-specific usage total.
    const allowances = { free: 8000, plus: 250000, pro: 2000000 };
    const allowance = allowances[String(provider.plan || "").toLowerCase()];
    const remaining = provider.creditsRemaining;
    if (!allowance || typeof remaining !== "number" || !isFinite(remaining) || remaining < 0
            || (provider.stale === true && !provider.lastUpdated))
        return [];
    return [{
        label: qsTr("Monthly plan credits"),
        usagePercent: Math.max(0, Math.min(100, (1 - remaining / allowance) * 100)),
        resetText: countdown(provider.resetAt, nowMs),
        statusText: remaining > allowance ? qsTr("Balance exceeds plan allowance")
            : qsTr("Plan allowance: %1 credits").replace("%1", allowance),
    }];
}

function card(providerId, provider, nowMs) {
    const result = usageCard(providerId, provider, nowMs);
    if (result)
        result.canLogout = !!ACCOUNT_COMMANDS[providerId] && !(providerId === "antigravity" && !result.connected);
    return result;
}

function usageCard(providerId, provider, nowMs) {
    const definition = providerDefinition(providerId);
    if (providerId === "fish_audio") {
        const available = !(provider.stale === true && !provider.lastUpdated);
        const reconnect = (provider.error || "").toLowerCase().includes("kodebar login fish-audio");
        return {
            providerId: providerId, title: definition.title, rows: fishAudioRows(provider, nowMs),
            stale: provider.stale === true, lastUpdated: provider.lastUpdated || "",
            error: reconnect ? qsTr("Reconnect Fish Audio to update credits.") : String(provider.error || ""),
            detailText: available ? qsTr("%1 · %2 credits remaining").replace("%1", planName(provider.plan))
                .replace("%2", provider.creditsRemaining) : qsTr("Unavailable"),
            secondaryText: available ? qsTr("%1 · %2 extra credits · %3").replace("%1", provider.teamName)
                .replace("%2", provider.extraCredits).replace("%3", countdown(provider.resetAt, nowMs)) : "",
            connected: available && !reconnect,
            actionLabel: reconnect ? qsTr("Reconnect Fish Audio") : qsTr("Sign in with Fish Audio"),
        };
    }
    if (providerId === "x_premium") {
        const labels = { "grok-bot": qsTr("Grok Bot"), "grok-chat": qsTr("Chat"), "cursor": qsTr("Cursor") };
        const breakdown = (provider.products || []).map(function(product) {
            return qsTr("%1: %2% of weekly allowance").replace("%1", labels[product.product] || product.product)
                .replace("%2", (Math.round(product.usagePercent * 10) / 10).toString());
        }).join(" · ");
        return {
            providerId: providerId, title: definition.title, rows: goRows(provider, nowMs),
            stale: provider.stale === true, lastUpdated: provider.lastUpdated || "",
            error: errorText(provider.error), detailText: qsTr("Shared weekly allowance"),
            secondaryText: breakdown, connected: !isAuthenticationError(provider.error), actionLabel: qsTr("Sign in with Grok"),
        };
    }
    if (providerId === "antigravity") {
        const needsLogin = /sign in with agy/i.test(provider.error || "");
        return {
            providerId: providerId,
            title: definition.title,
            rows: antigravityRows(provider, nowMs),
            stale: provider.stale === true,
            lastUpdated: provider.lastUpdated || "",
            error: needsLogin ? qsTr("No usable agy session found.") : String(provider.error || ""),
            detailText: "",
            secondaryText: "",
            connected: !needsLogin,
            actionLabel: qsTr("Sign in with agy"),
        };
    }
    if (providerId === "opencode_go") {
        return {
            providerId: providerId,
            title: definition.title,
            rows: goRows(provider, nowMs),
            stale: provider.stale === true,
            lastUpdated: provider.lastUpdated || "",
            error: errorText(provider.error),
            detailText: "",
            secondaryText: "",
            connected: !isAuthenticationError(provider.error),
            actionLabel: isAuthenticationError(provider.error) ? qsTr("Reconnect OpenCode") : qsTr("Sign in with OpenCode"),
        };
    }
    if (providerId === "opencode_zen") {
        return {
            providerId: providerId,
            title: definition.title,
            rows: [],
            stale: provider.stale === true,
            lastUpdated: provider.lastUpdated || "",
            error: errorText(provider.error),
            detailText: qsTr("Balance %1").replace("%1", provider.balanceFormatted || qsTr("Unavailable")),
            secondaryText: provider.useBalance
                ? qsTr("Auto-reload $%1 at $%2").replace("%1", provider.reloadAmount).replace("%2", provider.reloadTrigger)
                : qsTr("Auto-reload off"),
            connected: !isAuthenticationError(provider.error),
            actionLabel: "",
        };
    }
    if (providerId === "chatgpt") {
        return {
            providerId: providerId,
            title: definition.title,
            rows: chatGptRows(provider, nowMs),
            stale: provider.stale === true,
            lastUpdated: provider.lastUpdated || "",
            error: errorText(provider.error),
            detailText: planName(provider.planType),
            secondaryText: "",
            connected: !isAuthenticationError(provider.error),
            actionLabel: isAuthenticationError(provider.error) ? qsTr("Reconnect ChatGPT") : qsTr("Sign in with ChatGPT"),
        };
    }
    return null;
}

function setupCard(providerId) {
    const definition = providerDefinition(providerId);
    return {
        providerId: providerId,
        title: definition.title,
        rows: [],
        stale: false,
        lastUpdated: "",
        error: "",
        detailText: definition.setup,
        secondaryText: qsTr("No Snapshot data yet"),
        connected: false,
        actionLabel: providerId === "antigravity" ? qsTr("Sign in with agy")
            : providerId === "fish_audio" ? qsTr("Sign in with Fish Audio")
            : providerId === "x_premium" ? qsTr("Sign in with Grok")
            : providerId === "chatgpt" ? qsTr("Sign in with ChatGPT")
            : providerId === "opencode_go" ? qsTr("Start guided login")
            : "",
    };
}

function providerIds(savedOrder) {
    const defaults = PROVIDERS.map(function(provider) { return provider.id; });
    const saved = typeof savedOrder === "string" ? savedOrder.split(",") : [];
    const ordered = [];
    saved.concat(defaults).forEach(function(providerId) {
        providerId = providerId.trim();
        if (defaults.indexOf(providerId) !== -1 && ordered.indexOf(providerId) === -1)
            ordered.push(providerId);
    });
    return ordered;
}

function cards(snapshot, nowMs, enabledProviders, savedOrder) {
    if (!snapshot || typeof snapshot !== "object")
        snapshot = {};
    return providerIds(savedOrder).filter(function(providerId) {
        if (enabledProviders)
            return enabledProviders[providerId] !== false;
        return snapshot[providerId] !== undefined;
    }).map(function(providerId) {
        return snapshot[providerId] === undefined
            ? setupCard(providerId)
            : card(providerId, snapshot[providerId], nowMs);
    });
}
