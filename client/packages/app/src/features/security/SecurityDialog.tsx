import { ShieldCheckIcon } from "@phosphor-icons/react";
import { Button, Dialog, DialogTrigger, Modal, ModalOverlay } from "react-aria-components";
import { useSecurityChanges } from "@/api/hooks";
import { usePasskeyTransport } from "@/features/auth/passkeyTransport";
import {
  dialogClass,
  fullScreenOverlayClass,
  planesModalClass,
  secondaryButtonClass,
  touchFullScreenClass,
} from "@/features/invites/dialog";
import { DialogHeading } from "@/features/layout/DialogHeading";
import { UnsavedChangesGuard } from "@/features/layout/UnsavedChangesGuard";
import { useMessages } from "@/i18n/context";
import { SecurityPanel } from "./SecurityPanel";
import { settingAnchor } from "@/features/settings-search/anchor";
import { OpensForSetting } from "@/features/settings-search/settingDialogs";

/** Opens the security settings from the settings dialog. */
export function SecurityDialog() {
  const m = useMessages();
  const transport = usePasskeyTransport();
  const changes = useSecurityChanges();
  return (
    <UnsavedChangesGuard>
      {(guard) => (
        <DialogTrigger isOpen={guard.isOpen} onOpenChange={guard.onOpenChange}>
          <OpensForSetting dialog="security" open={guard.open} />
          <Button
            className={secondaryButtonClass + " flex items-center gap-1.5 self-start"}
            {...settingAnchor("user.security")}
          >
            <ShieldCheckIcon size={16} aria-hidden="true" />
            {m.security.open}
          </Button>
          <ModalOverlay isDismissable className={fullScreenOverlayClass}>
            <Modal className={planesModalClass + " " + touchFullScreenClass}>
              <Dialog className={dialogClass}>
                <DialogHeading>{m.security.title}</DialogHeading>
                <SecurityPanel transport={transport} changes={changes} />
              </Dialog>
            </Modal>
          </ModalOverlay>
        </DialogTrigger>
      )}
    </UnsavedChangesGuard>
  );
}
