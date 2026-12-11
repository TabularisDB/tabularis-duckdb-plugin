// Tabularis supplies React and the plugin API in the isolated UI frame.
var __tabularis_plugin__ = (() => {
    const h = React.createElement;
    const {usePluginAccount, usePluginModal} = __TABULARIS_API__;
    const buttonClass = "px-3 py-2 rounded-md border border-strong bg-base text-sm text-primary";

    function ConnectionForm({onSaved, connectionName}) {
        const account = usePluginAccount("duckdb");
        const {closeModal} = usePluginModal();
        const [busy, setBusy] = React.useState(false);
        const [error, setError] = React.useState("");

        const form = React.useRef(null);

        async function submit() {
            if (busy || !form.current.reportValidity()) return;
            const data = new FormData(form.current);
            setBusy(true);
            setError("");
            try {
                const attempt = Array.from(crypto.getRandomValues(new Uint32Array(4))).join("-");
                await account.connect({token: data.get("token").trim(), attempt});
                await account.importConnection({
                    name: data.get("name").trim(),
                    database: data.get("database").trim(),
                    attempt,
                });
            } catch (reason) {
                setError(reason instanceof Error ? reason.message : String(reason));
                setBusy(false);
                return;
            }
            closeModal();
            await onSaved();
        }

        function field(label, name, options) {
            return h("label", {style: {display: "grid", gap: 4}}, label,
                h("input", {name, disabled: busy, className: "px-3 py-2 bg-base border border-strong rounded-md text-sm text-primary", ...options}));
        }
        // Plugin frames have allow-scripts only. Native form submissions are blocked.
        return h("form", {
            ref: form,
            onSubmit: event => event.preventDefault(),
            onKeyDown: event => {
                if (event.key === "Enter" && event.target.tagName === "INPUT") {
                    event.preventDefault();
                    void submit();
                }
            },
            style: {display: "grid", gap: 12},
        },
            field("Connection name", "name", {required: true, defaultValue: connectionName || "MotherDuck", maxLength: 256}),
            field("Database (optional)", "database", {placeholder: "Account default", spellCheck: false}),
            field("MotherDuck access token", "token", {type: "password", required: true, autoComplete: "off", spellCheck: false}),
            error && h("p", {role: "alert", className: "text-accent-error"}, error),
            h("button", {type: "button", className: buttonClass, disabled: busy, onClick: submit}, busy ? "Connecting…" : "Connect and save"));
    }

    return function MotherDuckAction({context}) {
        const {openModal} = usePluginModal();
        return h("button", {
            type: "button",
            className: buttonClass,
            onClick: () => openModal({
                title: "Connect to MotherDuck",
                size: "sm",
                content: h(ConnectionForm, {
                    connectionName: context.connectionName,
                    onSaved: context.onConnectionCreated,
                }),
            }),
        }, "Connect to MotherDuck");
    };
})();
