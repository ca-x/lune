declare module "mux.js" {
  export type Fragment = {
    type: string;
    initSegment: Uint8Array<ArrayBuffer>;
    data: Uint8Array<ArrayBuffer>;
  };
  const mux: {
    mp4: {
      Transmuxer: new () => {
        on(event: "data", listener: (fragment: Fragment) => void): void;
        push(bytes: Uint8Array): void;
        flush(): void;
      };
    };
  };
  export default mux;
}
