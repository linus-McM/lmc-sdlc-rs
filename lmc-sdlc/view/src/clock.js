// Keeps what the server does not know: the ages, and what the human opened. Each change of the page from
// the server writes over both, so they are put back at once.
const span = (s) =>
	s < 60 ? `${s}s` : s < 3600 ? `${Math.floor(s / 60)}m` : s < 86400 ? `${Math.floor(s / 3600)}h` : `${Math.floor(s / 86400)}d`;
const age = (at) => Math.max(0, Math.floor(Date.now() / 1000) - at);
// A long build is silent too, so silence is never called the end of an agent.
const heard = (s) => (s < 120 ? "working" : `quiet for ${span(s)}`);

const opened = new Set();
// The click comes before the element opens or closes.
document.addEventListener("click", (event) => {
	const details = event.target.closest("summary")?.parentElement;
	if (details) details.open ? opened.delete(details.id) : opened.add(details.id);
});

function tick() {
	for (const el of document.querySelectorAll("details")) {
		if (el.open !== opened.has(el.id)) el.open = opened.has(el.id);
	}
	for (const el of document.querySelectorAll("time")) {
		const { since, seen } = el.dataset;
		const text = since ? span(age(since)) : heard(age(seen));
		if (el.textContent !== text) el.textContent = text;
	}
}
tick();
setInterval(tick, 1000);
new MutationObserver(tick).observe(document.body, { childList: true, subtree: true, characterData: true, attributes: true, attributeFilter: ["data-since", "data-seen", "open"] });

// The server ends with the Claude Code session that started it.
setInterval(async () => {
	const up = await fetch("style.css", { method: "GET", cache: "no-store" }).then((r) => r.ok, () => false);
	document.documentElement.classList.toggle("lost", !up);
}, 5000);
