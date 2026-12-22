export function WelcomeArt() {
  return (
    <svg
      aria-hidden
      className="art"
      width="320"
      height="184"
      viewBox="0 0 320 184"
      fill="none"
    >
      <defs>
        <pattern id="dots" width="13" height="13" patternUnits="userSpaceOnUse">
          <circle cx="2" cy="2" r="1" fill="currentColor" opacity=".22" />
        </pattern>
        <radialGradient id="halo">
          <stop stopColor="white" />
          <stop offset="1" stopColor="white" stopOpacity="0" />
        </radialGradient>
        <mask id="fade">
          <ellipse cx="160" cy="92" rx="160" ry="92" fill="url(#halo)" />
        </mask>
        <linearGradient id="card" x1="0" y1="0" x2=".8" y2="1">
          <stop stopColor="#659aff" />
          <stop offset="1" stopColor="#204de1" />
        </linearGradient>
        <linearGradient id="base">
          <stop stopColor="#99bbff" />
          <stop offset="1" stopColor="#476ce8" />
        </linearGradient>
      </defs>
      <rect width="320" height="184" mask="url(#fade)" fill="url(#dots)" />
      <g
        stroke="currentColor"
        strokeWidth="1.25"
        strokeDasharray="4 5"
        opacity=".4"
      >
        <path d="M46 116 133 66M183 120l86-50M63 48l186 108M91 149l136-79" />
      </g>
      <g strokeWidth="1.6" strokeLinejoin="round">
        <path
          d="M86 113v9q0 5 6 8l59 33q9 5 18 0l59-33q6-3 6-8v-9"
          fill="url(#base)"
          stroke="#567be5"
        />
        <path
          d="M92 106q-12 7 0 14l59 33q9 5 18 0l59-33q12-7 0-14l-59-33q-9-5-18 0Z"
          fill="#cee1ff"
          stroke="#86adfa"
        />
        <path
          d="M86 94v8q0 5 6 8l59 33q9 5 18 0l59-33q6-3 6-8v-8"
          fill="url(#base)"
          stroke="#567be5"
        />
        <path
          d="M92 87q-12 7 0 14l59 33q9 5 18 0l59-33q12-7 0-14l-59-33q-9-5-18 0Z"
          fill="#edf5ff"
          stroke="#92b6ff"
        />
        <path
          d="M86 71v9q0 5 6 8l59 33q9 5 18 0l59-33q6-3 6-8v-9"
          fill="#2046c1"
          stroke="#2549c7"
        />
        <path
          d="M92 64q-12 7 0 14l59 33q9 5 18 0l59-33q12-7 0-14l-59-33q-9-5-18 0Z"
          fill="url(#card)"
          stroke="#5585fd"
        />
        <path
          d="m126 72 32-19q2-1 4 0l32 19-12 7-13-7v18l-9 5-9-5V72l-13 7Z"
          fill="#f9fdff"
        />
        <path d="m151 66 9-5 9 5v23l-9 5-9-5Z" fill="#fff" />
      </g>
      <g stroke="currentColor" strokeLinecap="round" strokeWidth="2">
        <path d="M81 38h10m-5-5v10M244 119h10m-5-5v10" />
        <circle cx="60" cy="107" r="3" />
        <circle cx="236" cy="48" r="4" />
      </g>
    </svg>
  );
}
