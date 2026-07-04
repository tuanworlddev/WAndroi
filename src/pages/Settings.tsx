import { Card } from "../components/ui";
import { useApp } from "../store";

export default function Settings() {
  const sdkStatus = useApp((s) => s.sdkStatus);

  return (
    <div className="mx-auto max-w-3xl space-y-4">
      <h1 className="text-lg font-semibold">Settings</h1>
      <Card title="Android SDK">
        <div className="text-sm text-gray-600 dark:text-gray-300">
          {sdkStatus?.sdk_root ?? "Not detected"}
        </div>
      </Card>
    </div>
  );
}
