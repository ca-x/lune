import { useMemo } from 'react';
import qrcode from 'qrcode-generator';
import { useText } from './preferences';

export default function TVBoxQr({ address }: { address: string }) {
  const t = useText();
  const image = useMemo(() => {
    try {
      const qr = qrcode(0, 'M');
      qr.addData(address);
      qr.make();
      return qr.createDataURL(5, 20);
    } catch {
      return undefined;
    }
  }, [address]);

  return image ? (
    <img className="int-subscription-qr" src={image} alt={t('TVBox 配置地址二维码', 'QR code for the TVBox configuration URL')} />
  ) : (
    <p role="status">{t('无法生成二维码。请关闭此窗口并复制地址。', 'Could not create the QR code. Close this window and copy the URL.')}</p>
  );
}
