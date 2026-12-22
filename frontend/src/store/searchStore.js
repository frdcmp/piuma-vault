import { create } from "zustand";

// Whether the Ctrl+K palette is open, so any button can open it.
const useSearchStore = create((set) => ({
	open: false,
	show: () => set({ open: true }),
	hide: () => set({ open: false }),
}));

export default useSearchStore;
