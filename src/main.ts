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
/** Pencarian terakhir; Enter menunggunya supaya tidak membuka hasil lama. */
let pending: Promise<void> = Promise.resolve();
/** Pesan saat Kilat dibuka; tampil sampai jendela ditutup. */
let notice = "";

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

function render(next: Item[], text = "", selection = 0): void {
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
  select(selection);
  fitWindow();
}

/** Kotak kosong menampilkan yang sering dibuka. `keep` mempertahankan baris yang dipilih. */
function search(keep = false): void {
  pending = runSearch(keep).catch(() => undefined);
}

async function runSearch(keep: boolean): Promise<void> {
  const id = ++searchId;
  const query = input.value.trim();
  const response = await invoke<SearchResponse>("search", { query });
  if (id !== searchId) return; // Sudah ada ketikan yang lebih baru.

  const current = keep ? items[selected]?.id : undefined;
  const selection = Math.max(0, response.items.findIndex((item) => item.id === current));
  if (query === "") {
    render(response.items, notice, selection);
    return;
  }

  const indexing = response.filesReady ? "" : "Mengindeks file, hasil belum lengkap…";
  if (response.items.length > 0) {
    const text = response.items.length <= MAX_ROWS_WITH_MESSAGE ? indexing : "";
    render(response.items, text, selection);
  } else if (indexing) render([], indexing);
  else if (!response.ready) render([], "Memuat daftar aplikasi…");
  else render([], "Tidak ada yang cocok.");
}

async function open(item: Item | undefined, command: "launch" | "reveal" = "launch"): Promise<void> {
  if (!item || opening) return;
  opening = true;
  try {
    await invoke(command, { id: item.id });
  } catch (error) {
    const what = command === "reveal" ? `lokasi ${item.name}` : item.name;
    render([], `Gagal membuka ${what}: ${String(error)}`);
  } finally {
    opening = false;
  }
}

async function openSelected(command: "launch" | "reveal"): Promise<void> {
  const query = input.value;
  let waited: Promise<void>;
  do {
    waited = pending;
    await waited;
  } while (waited !== pending);
  // Sementara menunggu, jendela bisa sudah ditutup atau ketikan berubah.
  if (input.value === query) await open(items[selected], command);
}

function reset(): void {
  searchId++;
  // Id file adalah path-nya. Ikon aplikasi disimpan, ikon file tidak, supaya memori tidak menumpuk.
  for (const id of icons.keys()) {
    if (/^[A-Z]:\\/.test(id)) icons.delete(id);
  }
  input.value = "";
  notice = "";
  render([]);
  // Disiapkan sekarang, supaya sudah ada saat jendela dibuka lagi.
  search();
}

input.addEventListener("input", () => search());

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
      if (!event.repeat) void openSelected(event.ctrlKey ? "reveal" : "launch");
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
  await listen("window-shown", () => {
    input.focus();
    search(true);
  });
  await listen("window-hidden", reset);
  await listen("apps-updated", () => search(true));
  // Misalnya: Alt+Space sudah dipakai aplikasi lain.
  notice = (await invoke<string | null>("startup_notice")) ?? "";
  render([], notice);
  search();
  input.focus();
}

void start();
