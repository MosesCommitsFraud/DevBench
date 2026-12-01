import { describe } from "@effect/vitest";

import { createOxlintRuleHarness } from "../test/utils.ts";

const rule = createOxlintRuleHarness("devbench/no-sparkles-icon", {
  filename: "apps/web/src/components/chat/Example.tsx",
});

describe("devbench/no-sparkles-icon", () => {
  rule.valid(
    "allows icons that name the action",
    `
      import { BotIcon, ShieldCheckIcon } from "lucide-react";
      import IconRobot from "@tabler/icons-react/IconRobot";
    `,
  );

  rule.valid(
    "allows copy and identifiers that mention sparkles",
    `
      const NIGHTLY_SPARKLES = [];
      const label = "Add some sparkles to the release notes";
    `,
  );

  rule.invalid("reports Lucide sparkles icons", `import { SparklesIcon } from "lucide-react";`);

  rule.invalid(
    "reports every Lucide sparkle variant",
    `import { Sparkle, WandSparklesIcon, LucideSparkles } from "lucide-react";`,
  );

  rule.invalid("reports Lucide icon nodes", `import { Sparkles } from "lucide";`);

  rule.invalid(
    "reports Tabler sparkles deep imports",
    `import IconSparkles from "@tabler/icons-react/IconSparkles";`,
  );
});
