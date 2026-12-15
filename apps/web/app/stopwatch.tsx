export function Stopwatch() {
  return (
    <svg
      viewBox="0 0 360 290"
      aria-hidden="true"
      className="hidden w-1/3 shrink-0 text-ink sm:block lg:w-3/10 xl:w-1/3"
      stroke="currentColor"
      strokeWidth="5"
      strokeLinecap="round"
      strokeLinejoin="round"
      fill="none"
    >
      <ellipse cx="181" cy="264" rx="111" ry="8" fill="currentColor" opacity=".12" stroke="none" />
      <path d="M39 88h64M15 105h47m-45 74h42m-19 13h20" />
      <path
        className="fill-prompt"
        d="M79 19q1 19 17 21-16 2-17 21-2-19-17-21 15-2 17-21Zm220 62q2 24 21 26-19 3-21 26-2-23-20-26 18-2 20-26Z"
      />
      {/* Stride, with a pair of high-tops */}
      <path strokeWidth="13" d="M165 188q-23 63-79 31m111-29q15 5 47 43" />
      <g className="fill-accent">
        <path d="M97 207 79 231q-18-11-26 6-9 11-20 1-12-12 20-47 12-13 23 0Z" />
        <path d="M229 230 255 211q9 15 23 9 23-9 29 9 5 10-8 14l-48 14Z" />
      </g>
      <path
        className="fill-panel"
        d="M33 238q-9-15 23-49l8 7q-29 32-24 46Zm213 13 61-23q6 12-8 16l-45 17Z"
      />
      <path className="stroke-panel" d="m69 202 6-7m1 13 6-7m179 25 4 7m5-9 4 6" />
      <path strokeWidth="12" d="M113 126q-34-15-51 19m171-2q49 38 67 7" />
      <path
        className="fill-panel"
        d="M72 144q-23-19-37 1-10 13 1 17 2 9 12 7 6 7 14-4 11 3 12-10Z
        M289 146q-1-13 9-9 17-19 25-4 13 3 6 16 1 17-22 16Z"
      />
      <g transform="rotate(14 178 128)">
        <path className="fill-panel" d="M167 54V26h23v28Zm60 14 15-19 16 13-17 19Z" />
        <rect x="154" y="14" width="49" height="18" rx="6" className="fill-accent" />
        <circle cx="173" cy="133" r="82" fill="currentColor" />
        <circle cx="181" cy="125" r="82" className="fill-accent" />
        <circle cx="181" cy="125" r="66" className="fill-canvas" />
        <path d="M181 69v8m0 96v8m-56-56h8m96 0h8" />
        <g fill="currentColor" stroke="none">
          <ellipse cx="168" cy="114" rx="6" ry="13" />
          <ellipse cx="204" cy="114" rx="6" ry="13" />
        </g>
        <path d="M161 140q28 31 51-4m-56 7 9-7" />
      </g>
    </svg>
  );
}
