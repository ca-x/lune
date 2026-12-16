import IdentityDialog from "./IdentityDialog";
import { Button } from "./ui";
import { useLang } from "./preferences";
import { PurchasePanel, type ConfirmationProps } from "@lib-x/cherrystore-sdk";
export function CherryPurchase(props: {
  renew: () => Promise<unknown>;
  install: (file: string) => Promise<void>;
  owner?: string;
  host?: string;
  email?: string;
}) {
  const en = useLang().startsWith("en");
  const t = (zh: string, us: string) => (en ? us : zh);
  return (
    <PurchasePanel
      {...props}
      Confirmation={PurchaseConfirmation}
      gateway="https://store.czyt.eu.org"
      product="81c1822e-0ae1-47da-be08-a0ec84e716db"
      en={en}
      brand={["月白", "LUNE"]}
      support="fnme@duck.com"
      usage={t(
        "仅提供软件功能，不提供片源或内容版权。仅使用获授权的内容和订阅，不得规避技术保护措施。",
        "Software only. No content or streaming rights are included. Use authorized sources and respect technical protections.",
      )}
    />
  );
}

function PurchaseConfirmation({ title, message, back, accept, dismiss }: ConfirmationProps) {
  return (
    <IdentityDialog title={title} onDismiss={dismiss}>
      <p>{message}</p>
      <footer>
        <Button autoFocus onPress={dismiss}>{back}</Button>
        <Button className="identity-danger" onPress={accept}>{title}</Button>
      </footer>
    </IdentityDialog>
  );
}
