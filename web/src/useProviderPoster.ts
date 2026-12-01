import { useEffect, useState } from "react";
import { anonymousFetch } from "./providerData";
import {
  type Catalogue,
  resolveImage,
  useProviderRoutes,
} from "./providerRoutes";

export function useProviderPoster(original: string, provider?: Catalogue) {
  const routes = useProviderRoutes();
  const { src, custom } = resolveImage(original, routes, provider);
  const [loaded, setLoaded] = useState<{ source: string; objectUrl: string }>();
  useEffect(() => {
    if (!custom) {
      setLoaded(undefined);
      return;
    }
    const controller = new AbortController();
    let objectUrl: string | undefined;
    async function load() {
      const response = await anonymousFetch(src, controller.signal);
      const blob = await response.blob();
      if (controller.signal.aborted || !blob.type.startsWith("image/")) return;
      objectUrl = URL.createObjectURL(blob);
      setLoaded({ source: src, objectUrl });
    }
    void load().catch(() => {
      /* The card displays its artwork placeholder. */
    });
    return () => {
      controller.abort();
      if (objectUrl) URL.revokeObjectURL(objectUrl);
    };
  }, [custom, src]);
  return custom ? (loaded?.source === src ? loaded.objectUrl : "") : src;
}
