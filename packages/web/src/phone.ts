import { createSignal, onCleanup } from "solid-js";

export function usePhone() {
  const media = matchMedia("(max-width: 600px)");
  const [phone, setPhone] = createSignal(media.matches);
  const change = () => setPhone(media.matches);
  media.addEventListener("change", change);
  onCleanup(() => media.removeEventListener("change", change));
  return phone;
}
