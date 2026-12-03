import type { SVGProps } from "react";

/** The DevBench symbol in one colour: two overlapping circles with the overlap cut out. */
export function DevBenchMark(props: SVGProps<SVGSVGElement>) {
  return (
    <svg {...props} viewBox="30.5 56 195 140" xmlns="http://www.w3.org/2000/svg">
      <path
        d="M34.5 126A66 66 0 1 0 166.5 126A66 66 0 1 0 34.5 126ZM89.5 126A66 66 0 1 0 221.5 126A66 66 0 1 0 89.5 126Z"
        fill="currentColor"
        fillRule="evenodd"
      />
    </svg>
  );
}

/* oxlint-disable shadcn/no-raw-colors -- fixed brand colours, the same in every theme */
/** The DevBench symbol in its brand colours, drawn without ids so it can repeat on a page. */
export function DevBenchColorMark(props: SVGProps<SVGSVGElement>) {
  return (
    <svg {...props} viewBox="30.5 56 195 140" xmlns="http://www.w3.org/2000/svg">
      <circle cx="100.5" cy="126" fill="#2457e6" r="66" />
      <circle cx="155.5" cy="126" fill="#2dd4bf" r="66" />
      <path d="M128 66A66 66 0 0 1 128 186A66 66 0 0 1 128 66Z" fill="#0f1b3d" />
    </svg>
  );
}
