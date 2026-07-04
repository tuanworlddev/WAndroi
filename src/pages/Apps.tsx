import { Card, EmptyState } from "../components/ui";

export default function Apps() {
  return (
    <div className="mx-auto max-w-5xl space-y-4">
      <h1 className="text-lg font-semibold">Apps</h1>
      <Card>
        <EmptyState
          icon="◱"
          title="No running device"
          hint="Start a device to install and manage apps."
        />
      </Card>
    </div>
  );
}
