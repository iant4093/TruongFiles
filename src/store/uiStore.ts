import { create } from 'zustand';
import type { Side } from './panesStore';

type Overlay = 'locations' | 'shortcuts' | null;
export const useUI = create<{
  editing: Side | null;
  overlay: Overlay;
  edit: (side: Side | null) => void;
  show: (overlay: Overlay) => void;
}>((set) => ({
  editing: null,
  overlay: null,
  edit: (editing) => set({ editing, overlay: null }),
  show: (overlay) => set({ overlay, editing: null }),
}));
