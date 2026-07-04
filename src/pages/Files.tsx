import { Card, EmptyState } from "../components/ui";

export default function Files() {
  return (
    <div className="mx-auto max-w-5xl space-y-4">
      <h1 className="text-lg font-semibold">Files</h1>
      <Card>
        <EmptyState
          icon="🗀"
          title="No running device"
          hint="Start a device to browse and transfer files."
        />
      </Card>
    </div>
  );
}
