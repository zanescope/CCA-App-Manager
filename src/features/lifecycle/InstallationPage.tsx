import { CodexArchiveImportSection } from "./CodexArchiveImportSection";
import { DeepCleanSection } from "./DeepCleanSection";
import { InstallerCatalogSection } from "./InstallerCatalogSection";
import { ManagedUninstallSection } from "./ManagedUninstallSection";
import { LifecycleController } from "./useLifecycle";

interface InstallationPageProps {
  privacyMode: boolean;
  lifecycle: LifecycleController;
}

export function InstallationPage({ privacyMode, lifecycle }: InstallationPageProps) {
  return (
    <div className="stack-md">
      <InstallerCatalogSection privacyMode={privacyMode} lifecycle={lifecycle} />
      <DeepCleanSection privacyMode={privacyMode} lifecycle={lifecycle} />
      <ManagedUninstallSection privacyMode={privacyMode} lifecycle={lifecycle} />
      <CodexArchiveImportSection privacyMode={privacyMode} lifecycle={lifecycle} />
    </div>
  );
}
