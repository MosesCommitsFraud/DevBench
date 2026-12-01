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
