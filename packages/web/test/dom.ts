Object.assign(globalThis, {
  __UI_SDK_STRICT__: true,
  ResizeObserver: class {
    observe() {}
    unobserve() {}
    disconnect() {}
  },
  matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
});
Object.assign(Element.prototype, {
  getAnimations: () => [],
  scrollIntoView() {},
  checkVisibility: () => true,
});
Object.assign(HTMLElement.prototype, { showPopover() {}, hidePopover() {} });
Object.assign(document, { elementFromPoint: () => null, elementsFromPoint: () => [] });
const shown = document.createElement("style");
shown.textContent = "[popover] { display: block !important }";
document.head.append(shown);
