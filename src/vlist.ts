// Fixed-row-height virtual list: only the rows in view (plus a margin) are in the DOM,
// so a batch of thousands of links stays smooth. Redraws are batched per frame.

export class VirtualList<T> {
  private readonly spacer: HTMLElement;
  private readonly layer: HTMLElement;
  private items: T[] = [];
  private frame = 0;
  private lastKey = "";

  constructor(
    readonly viewport: HTMLElement,
    private readonly rowHeight: number,
    private readonly renderRow: (item: T, i: number) => string,
  ) {
    this.spacer = document.createElement("div");
    this.spacer.className = "vlist-spacer";
    this.layer = document.createElement("div");
    this.layer.className = "vlist-layer";
    this.spacer.append(this.layer);
    viewport.append(this.spacer);
    viewport.addEventListener("scroll", () => this.schedule(), { passive: true });
    new ResizeObserver(() => this.schedule(true)).observe(viewport);
  }

  setItems(items: T[]) {
    this.items = items;
    this.schedule(true);
  }

  /** Call after an item changed in place. */
  refresh() {
    this.schedule(true);
  }

  scrollToIndex(i: number) {
    const top = i * this.rowHeight;
    const vh = this.viewport.clientHeight;
    const cur = this.viewport.scrollTop;
    if (top < cur) this.viewport.scrollTop = top;
    else if (top + this.rowHeight > cur + vh) this.viewport.scrollTop = top + this.rowHeight - vh;
  }

  isIndexVisible(i: number) {
    const top = i * this.rowHeight;
    const cur = this.viewport.scrollTop;
    return top >= cur && top + this.rowHeight <= cur + this.viewport.clientHeight;
  }

  private schedule(force = false) {
    if (force) this.lastKey = "";
    if (this.frame) return;
    this.frame = requestAnimationFrame(() => {
      this.frame = 0;
      this.draw();
    });
  }

  private draw() {
    const h = this.rowHeight;
    const total = this.items.length;
    this.spacer.style.height = `${total * h}px`;
    const top = this.viewport.scrollTop;
    const vh = this.viewport.clientHeight || 400;
    const start = Math.max(0, Math.floor(top / h) - 6);
    const end = Math.min(total, Math.ceil((top + vh) / h) + 6);
    const key = `${start}:${end}:${total}`;
    if (key === this.lastKey) return;
    this.lastKey = key;
    this.layer.style.transform = `translateY(${start * h}px)`;
    let html = "";
    for (let i = start; i < end; i++) html += this.renderRow(this.items[i], i);
    this.layer.innerHTML = html;
  }
}
