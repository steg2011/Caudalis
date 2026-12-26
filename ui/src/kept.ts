import { useCallback, useState } from "react";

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
