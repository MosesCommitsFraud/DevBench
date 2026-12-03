import { EnvironmentId } from "@devbench/contracts";
import { createFileRoute, redirect } from "@tanstack/react-router";

import { MachineScreenPage } from "../components/machines/MachineScreenPage";

// One screen in a window of its own, without the rest of the app. "-" is the machine's own desktop.
export const Route = createFileRoute("/screen/$environmentId/$machineId/$vmId")({
  beforeLoad: ({ context }) => {
    if (
      context.authGateState.status !== "authenticated" &&
      context.authGateState.status !== "hosted-static"
    ) {
      throw redirect({ to: "/pair", replace: true });
    }
  },
  component: function ScreenRoute() {
    const { environmentId, machineId, vmId } = Route.useParams();
    return (
      <MachineScreenPage
        environmentId={EnvironmentId.make(environmentId)}
        machineId={machineId}
        vmId={vmId === "-" ? null : vmId}
      />
    );
  },
});
