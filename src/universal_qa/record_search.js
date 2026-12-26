// Executed inside the origin-checked browser inventory. Return only matches
// against known values, never the surrounding records or their raw contents.
if (scene() !== data.scene) return {stale:true};
const fold = value => normalize(value).toLowerCase().replace(/[\u200e\u200f]/g, '');
const phrase = fold(data.query);
const controlMatch = controls().some(el => fold(name(el)).includes(phrase));
const found = !!phrase && fold(document.body.innerText).includes(phrase);
const values = [...new Set(data.values)];
if (!found || !values.length) return {found, controlMatch, records:[], truncated:false};

function formats(value) {
    const variants = new Set([value]);
    const locales = new Set(['en-US', navigator.language, document.documentElement.lang]);
    if (/^\d{4}-\d{2}-\d{2}$/.test(value)) {
        const date = new Date(value + 'T00:00:00Z');
        if (!Number.isFinite(+date) || date.toISOString().slice(0,10)!==value) return [];
        for (const locale of locales) {
            if (!locale) continue;
            for (const month of ['short','long']) {
                try {
                    variants.add(fold(date.toLocaleDateString(locale, {year:'numeric', month, day:'numeric', timeZone:'UTC'})));
                } catch { /* Ignore invalid page language tags. */ }
            }
        }
    } else if (/^([01]\d|2[0-3]):[0-5]\d$/.test(value)) {
        const [hh, mm] = value.split(':');
        const hour = Number(hh);
        variants.add(hour + ':' + mm);
        variants.add((hour % 12 || 12) + ':' + mm + (hour < 12 ? ' am' : ' pm'));
    } else return [];
    return [...variants];
}

const semantic = 'tr,li,article,[role=row],[role=listitem]';
function recordFor(el) {
    const row = el.closest(semantic);
    if (row) return row;
    for (let item=el; item && item !== document.body; item=item.parentElement) {
        if (!item.matches('div,section') || item.children.length < 2 || item.querySelector(semantic)) continue;
        const peers = item.parentElement?.children;
        if (!peers || peers.length < 2) continue;
        const same = peer => peer && peer.tagName === item.tagName &&
            peer.childElementCount === item.childElementCount &&
            [...item.children].every((child,i) => peer.children[i].tagName === child.tagName);
        if (same(item.previousElementSibling) || same(item.nextElementSibling)) return item;
    }
}
const candidates = new Set();
const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
while (walker.nextNode()) {
    const node = walker.currentNode;
    const el = node.parentElement;
    if (!el || !fold(node.nodeValue).includes(phrase) || !visible(el) ||
        el.closest('script,style,select,textarea,[contenteditable]')) continue;
    const row = recordFor(el);
    if (row && fold(row.innerText).includes(phrase)) candidates.add(row);
    if (candidates.size > 20) break;
}
const expected = values.map(value => [value, formats(value)]);
const records = [];
for (const row of [...candidates].slice(0,20)) {
    const lines = new Set(row.innerText.split(/[\n\t]/).map(fold));
    const matches = expected.filter(([,variants]) => variants.some(v => lines.has(v)));
    records.push({matched_values:matches.map(([value]) => value)});
}
return {found,controlMatch,records,truncated:candidates.size>20};
