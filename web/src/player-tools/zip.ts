/** Uncompressed ZIP with data descriptors. Only central-directory metadata is retained. */
export type Disk = {
  write: (data: Uint8Array<ArrayBuffer>) => Promise<void>;
  truncate: (size: number) => Promise<void>;
  seek: (position: number) => Promise<void>;
};
type Entry = {
  name: Uint8Array<ArrayBuffer>;
  offset: number;
  size: number;
  crc: number;
};
const crcTable = Uint32Array.from({ length: 256 }, (_, value) => {
  for (let bit = 0; bit < 8; bit++)
    value = (value >>> 1) ^ (value & 1 ? 0xedb88320 : 0);
  return value;
});
function header(size: number, sign: number) {
  const bytes = new Uint8Array(size),
    view = new DataView(bytes.buffer);
  view.setUint32(0, sign, true);
  return {
    bytes,
    short: (p: number, v: number) => view.setUint16(p, v, true),
    long: (p: number, v: number) => view.setUint32(p, v, true),
  };
}
export class Zip {
  private disk: Disk;
  private entries: Entry[] = [];
  position = 0;
  constructor(disk: Disk) {
    this.disk = disk;
  }
  private async append(bytes: Uint8Array<ArrayBuffer>) {
    if (this.position + bytes.length >= 0xffffffff) throw new Error("large");
    await this.disk.write(bytes);
    this.position += bytes.length;
  }
  async entry(filename: string) {
    const name = new TextEncoder().encode(filename),
      offset = this.position;
    const local = header(30, 0x04034b50);
    local.short(4, 20);
    local.short(6, 8);
    local.short(12, 33);
    local.short(26, name.length);
    await this.append(local.bytes);
    await this.append(name);
    const start = this.position;
    let crc = 0xffffffff;
    return {
      write: async (bytes: Uint8Array<ArrayBuffer>) => {
        await this.append(bytes);
        for (let i = 0; i < bytes.length; i++)
          crc = crcTable[(crc ^ bytes[i]) & 255] ^ (crc >>> 8);
      },
      reset: async () => {
        await this.disk.truncate(start);
        await this.disk.seek(start);
        this.position = start;
        crc = 0xffffffff;
      },
      finish: async () => {
        const size = this.position - start;
        crc = (crc ^ 0xffffffff) >>> 0;
        const trailer = header(16, 0x08074b50);
        trailer.long(4, crc);
        trailer.long(8, size);
        trailer.long(12, size);
        await this.append(trailer.bytes);
        this.entries.push({ name, crc, size, offset });
      },
    };
  }
  async finish() {
    const start = this.position;
    for (const e of this.entries) {
      const row = header(46, 0x02014b50);
      row.short(4, 20);
      row.short(6, 20);
      row.short(8, 8);
      row.short(14, 33);
      row.long(16, e.crc);
      row.long(20, e.size);
      row.long(24, e.size);
      row.short(28, e.name.length);
      row.long(42, e.offset);
      await this.append(row.bytes);
      await this.append(e.name);
    }
    const end = header(22, 0x06054b50);
    end.short(8, this.entries.length);
    end.short(10, this.entries.length);
    end.long(12, this.position - start);
    end.long(16, start);
    await this.append(end.bytes);
  }
}
