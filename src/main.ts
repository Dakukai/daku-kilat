import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

interface Item {
  id: string;
  name: string;
  /** Lokasi file; null untuk aplikasi. */
  folder: string | null;
}

interface SearchResponse {
  /** false selama pemindaian Start Menu pertama belum selesai. */
  ready: boolean;
  /** false selama indeks file pertama belum selesai. */
  filesReady: boolean;
  items: Item[];
}

const SEARCH_HEIGHT = 64;
/** Lebih dari ini, pesan di bawah hasil tidak muat di jendela. */
const MAX_ROWS_WITH_MESSAGE = 6;

const input = document.querySelector<HTMLInputElement>("#query")!;
const list = document.querySelector<HTMLUListElement>("#results")!;
const message = document.querySelector<HTMLParagraphElement>("#message")!;

/** Promise per hasil, supaya setiap ikon hanya diminta sekali. */
const icons = new Map<string, Promise<string | null>>();

let items: Item[] = [];
let selected = 0;
let searchId = 0;
let opening = false;

function loadIcon(id: string): Promise<string | null> {
  let icon = icons.get(id);
  if (!icon) {
    icon = invoke<string | null>("app_icon", { id }).catch(() => null);
    icons.set(id, icon);
  }
  return icon;
}

/** Tinggi jendela mengikuti isi; Rust membatasi nilai maksimumnya. */
function fitWindow(): void {
  const extra = list.offsetHeight + message.offsetHeight;
  void invoke("set_height", { height: SEARCH_HEIGHT + extra });
}

function showMessage(text: string): void {
  message.textContent = text;
  message.hidden = text === "";
}

function select(index: number): void {
  selected = index;
  [...list.children].forEach((row, i) => {
    row.setAttribute("aria-selected", String(i === index));
  });
  if (items.length > 0) {
    input.setAttribute("aria-activedescendant", `result-${index}`);
  } else {
    input.removeAttribute("aria-activedescendant");
  }
}

function render(next: Item[], text = ""): void {
  items = next;
  list.replaceChildren(
    ...items.map((item, i) => {
      const row = document.createElement("li");
      row.id = `result-${i}`;
      row.setAttribute("role", "option");

      const icon = document.createElement("img");
      icon.className = "icon";
      icon.alt = "";
      void loadIcon(item.id).then((src) => {
        if (src) icon.src = src;
      });

      const name = document.createElement("span");
      name.className = "name";
      name.textContent = item.name;

      const text = document.createElement("div");
      text.className = "text";
      text.append(name);
      if (item.folder !== null) {
        const folder = document.createElement("span");
        folder.className = "folder";
        folder.textContent = item.folder;
        text.append(folder);
      }

      row.append(icon, text);
      // mousemove, bukan mouseenter: kursor yang diam tidak boleh merebut pilihan.
      row.addEventListener("mousemove", () => {
        if (selected !== i) select(i);
      });
      // Fokus tetap di kotak pencarian saat baris diklik.
      row.addEventListener("mousedown", (event) => event.preventDefault());
      row.addEventListener("click", () => void open(item));
      return row;
    }),
  );
  list.hidden = items.length === 0;
  input.setAttribute("aria-expanded", String(items.length > 0));
  showMessage(text);
  select(0);
  fitWindow();
}

async function search(): Promise<void> {
  const id = ++searchId;
  const query = input.value.trim();
  if (query === "") {
    render([]);
    return;
  }
  const response = await invoke<SearchResponse>("search", { query });
  if (id !== searchId) return; // Sudah ada ketikan yang lebih baru.

  const indexing = response.filesReady ? "" : "Mengindeks file, hasil belum lengkap…";
  if (response.items.length > 0) {
    render(response.items, response.items.length <= MAX_ROWS_WITH_MESSAGE ? indexing : "");
  } else if (indexing) render([], indexing);
  else if (!response.ready) render([], "Memuat daftar aplikasi…");
  else render([], "Tidak ada yang cocok.");
}

async function open(item: Item | undefined): Promise<void> {
  if (!item || opening) return;
  opening = true;
  try {
    await invoke("launch", { id: item.id });
  } catch (error) {
    render([], `Gagal membuka ${item.name}: ${String(error)}`);
  } finally {
    opening = false;
  }
}

function reset(): void {
  searchId++;
  // Id file adalah path-nya. Ikon aplikasi disimpan, ikon file tidak, supaya memori tidak menumpuk.
  for (const id of icons.keys()) {
    if (/^[A-Z]:\\/.test(id)) icons.delete(id);
  }
  input.value = "";
  render([]);
}

input.addEventListener("input", () => void search());

window.addEventListener("keydown", (event) => {
  if (event.isComposing) return;
  switch (event.key) {
    case "ArrowDown":
    case "ArrowUp": {
      event.preventDefault();
      if (items.length === 0) return;
      const step = event.key === "ArrowDown" ? 1 : -1;
      select((selected + step + items.length) % items.length);
      break;
    }
    case "Enter":
      event.preventDefault();
      if (!event.repeat) void open(items[selected]);
      break;
    case "Escape":
      event.preventDefault();
      void invoke("hide_window");
      break;
    case "Tab":
      event.preventDefault();
      break;
  }
});

if (import.meta.env.PROD) {
  window.addEventListener("contextmenu", (event) => event.preventDefault());
}

async function start(): Promise<void> {
  await listen("window-shown", () => input.focus());
  await listen("window-hidden", reset);
  await listen("apps-updated", () => {
    if (input.value.trim() !== "") void search();
  });
  // Misalnya: Alt+Space sudah dipakai aplikasi lain.
  const notice = await invoke<string | null>("startup_notice");
  render([], notice ?? "");
  input.focus();
}

void start();
