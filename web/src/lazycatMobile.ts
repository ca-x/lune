import "./lazycat-mobile.css";

type AndroidWindow = {
  EnableWebviewResize?: (enabled: boolean) => void;
  SetStatusBarColor?: (color: string) => void;
};
type FullscreenMethod = "GetFullScreenStatus" | "SetFullScreen" | "CancelFullScreen";
type IosMethod = FullscreenMethod | "GetDeviceVolume" | "SetDeviceVolume" | "GetScreenBrightness" | "SetScreenBrightness";
type IosHandler = { postMessage: (body: { funcUniqueID: string; params: number[] }) => unknown };
type IosReply = (id: string, value: unknown) => void;

const host = window as Window & {
  LzcClientBridgeHarmony?: unknown;
  lzc_window?: AndroidWindow;
  android?: Partial<Record<FullscreenMethod, () => unknown>>;
  webkit?: { messageHandlers?: Partial<Record<IosMethod, IosHandler>> };
  lzcAppSdk_sendCallBackFunc?: IosReply;
};

// The mobile WebShell markers used by @lazycatcloud/sdk.
const ua = navigator.userAgent;
const platform = host.LzcClientBridgeHarmony ? undefined
  : ua.includes("Lazycat_103") ? "ios"
  : ua.includes("Lazycat_101") ? "android"
  : undefined;

if (platform) document.documentElement.dataset.lazycatMobile = platform;
if (platform === "android") {
  // Android WebShell owns the status-bar and cutout boundaries of its WebView.
  document.querySelector('meta[name="viewport"]')?.setAttribute("content", "width=device-width, initial-scale=1");
}

function iosHandler(method: IosMethod) {
  if (platform !== "ios" || host.LzcClientBridgeHarmony) return;
  const handler = host.webkit?.messageHandlers?.[method];
  if (typeof handler?.postMessage === "function") return handler;
}

export function hasIosBridge(method: IosMethod): boolean {
  return Boolean(iosHandler(method));
}

const iosReplyPrefix = "lzc_lune_";
const iosReplies = new Map<string, (value: unknown) => void>();
let previousIosReply: IosReply | undefined;
let iosCall = 0;

function receiveIosReply(id: string, value: unknown) {
  if (typeof id === "string" && id.startsWith(iosReplyPrefix)) iosReplies.get(id)?.(value);
  else previousIosReply?.(id, value);
}

async function postIos(handler: IosHandler, expectsReply: boolean, params: number[] = []): Promise<unknown> {
  // AppCommon uses this message shape. Older iOS clients send the result to the SDK callback.
  if (host.lzcAppSdk_sendCallBackFunc !== receiveIosReply) {
    previousIosReply = host.lzcAppSdk_sendCallBackFunc;
    host.lzcAppSdk_sendCallBackFunc = receiveIosReply;
  }
  const funcUniqueID = `${iosReplyPrefix}${++iosCall}`;
  const body = { funcUniqueID, params };
  if (!expectsReply) return handler.postMessage(body);

  return new Promise((resolve, reject) => {
    function cleanup() {
      clearTimeout(timeout);
      iosReplies.delete(funcUniqueID);
    }
    function finish(value: unknown) {
      cleanup();
      resolve(value);
    }
    const timeout = window.setTimeout(() => finish(undefined), 1000);
    iosReplies.set(funcUniqueID, finish);
    void Promise.resolve().then(() => handler.postMessage(body)).then((value) => {
      if (value !== undefined) finish(value);
    }, (error: unknown) => {
      cleanup();
      reject(error);
    });
  });
}

export async function callIosBridge(method: IosMethod, ...params: number[]): Promise<unknown> {
  const handler = iosHandler(method);
  if (!handler) throw new Error("LazyCat iOS capability unavailable");
  const expectsReply = method.startsWith("Get");
  const result = await postIos(handler, expectsReply, params);
  if (expectsReply ? result === undefined : result === false) {
    throw new Error("LazyCat iOS capability did not complete");
  }
  return result;
}

function fullscreenBridge() {
  if (host.LzcClientBridgeHarmony) return;
  if (platform === "ios") {
    const status = iosHandler("GetFullScreenStatus");
    const enter = iosHandler("SetFullScreen");
    const exit = iosHandler("CancelFullScreen");
    if (status && enter && exit) return {
      status: () => postIos(status, true),
      enter: () => postIos(enter, false),
      exit: () => postIos(exit, false),
    };
  } else if (platform === "android" && host.android) {
    const bridge = host.android;
    const { GetFullScreenStatus, SetFullScreen, CancelFullScreen } = bridge;
    if (typeof GetFullScreenStatus === "function" && typeof SetFullScreen === "function" && typeof CancelFullScreen === "function") return {
      status: () => GetFullScreenStatus.call(bridge),
      enter: () => SetFullScreen.call(bridge),
      exit: () => CancelFullScreen.call(bridge),
    };
  }
}

let fullscreenTransition = Promise.resolve();

export function acquireLazyCatFullscreen() {
  if (!platform) return;
  let released = false;
  let restore: (() => unknown) | undefined;

  fullscreenTransition = fullscreenTransition.then(async () => {
    if (released) return;
    let bridge = fullscreenBridge();
    if (!bridge) {
      // Earlier clients lack the methods entirely. Allow a late injection without holding up web fullscreen.
      await new Promise((resolve) => window.setTimeout(resolve, 250));
      bridge = fullscreenBridge();
    }
    if (released || !bridge) return;
    if (await bridge.status() !== false || released) return;
    if (await bridge.enter() !== false) restore = bridge.exit;
  }).catch(() => {});

  return () => {
    released = true;
    // Restore after a pending enter finishes, before the next player asks for fullscreen.
    fullscreenTransition = fullscreenTransition.then(async () => { await restore?.(); }).catch(() => {});
  };
}

let resizeEnabled = false;
let statusColor: string | undefined;

export function syncLazyCatMobile(surface: string) {
  if (platform !== "android") return;
  const bridge = host.lzc_window;
  if (!resizeEnabled && typeof bridge?.EnableWebviewResize === "function") {
    try {
      bridge.EnableWebviewResize(true);
      resizeEnabled = true;
    } catch {
      // Older clients can expose the API before it is available.
    }
  }
  if (surface.startsWith("#") && surface !== statusColor && typeof bridge?.SetStatusBarColor === "function") {
    try {
      bridge.SetStatusBarColor(surface);
      statusColor = surface;
    } catch {
      // Keep the client's current bar color if the call fails.
    }
  }
}

if (platform === "android") {
  // Retry after the host has injected its interfaces and the stylesheet has loaded.
  window.addEventListener("pageshow", () => {
    syncLazyCatMobile(getComputedStyle(document.documentElement).getPropertyValue("--bg").trim());
  });
}
