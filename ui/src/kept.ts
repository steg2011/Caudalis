import { useCallback, useState } from "react";
import { ALL, type Layers } from "./layers";

/** Something about the looks of the pages that this browser remembers. */
export function useKept(name: string, first: boolean): [boolean, (value: boolean) => void] {
  const key = `caudalis-${name}`;
  const [value, setValue] = useState(() => (localStorage.getItem(key) ?? String(first)) === "true");
  const keep = useCallback(
    (next: boolean) => {
      localStorage.setItem(key, String(next));
      setValue(next);
    },
    [key],
  );
  return [value, keep];
}

/** The same for what the map shows. */
export function useLayers(): [Layers, (layers: Layers) => void] {
  const key = "caudalis-layers";
  const [layers, setLayers] = useState<Layers>(() => {
    try {
      return { ...ALL, ...(JSON.parse(localStorage.getItem(key) ?? "{}") as Partial<Layers>) };
    } catch {
      return ALL;
    }
  });
  const keep = useCallback((next: Layers) => {
    localStorage.setItem(key, JSON.stringify(next));
    setLayers(next);
  }, []);
  return [layers, keep];
}
