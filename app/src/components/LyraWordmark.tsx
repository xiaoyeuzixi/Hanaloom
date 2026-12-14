export function LyraWordmark() {
  return (
    <svg
      className="brand-wordmark"
      width="65"
      height="34"
      viewBox="0 0 138 72"
      role="img"
      aria-label={__APP_NAME__}
      fill="url(#lyra-ink)"
      fillRule="evenodd"
    >
      <defs>
        <linearGradient id="lyra-ink" gradientUnits="userSpaceOnUse" x1="8" y1="8" x2="128" y2="52">
          <stop stopColor="#d23269" />
          <stop offset="1" stopColor="#ec6243" />
        </linearGradient>
      </defs>
      <path d="M4 43C6 40 11 39 16 40C21 34 22 25 26 17C29 10 34 5 39 5C47 5 43 19 31 28L28 30C26 35 23 39 20 41C27 43 33 47 41 45L42 47C33 53 21 47 15 45C8 51 0 49 4 43ZM29 26C38 19 44 8 39 8C35 8 32 17 29 26ZM12 44C6 42 4 47 8 46C9 46 11 45 12 44Z" />
      <path d="M36 31C39 25 44 21 48 21C53 21 52 26 50 31L46 41C44 47 54 41 59 30L62 22L70 21L61 46C68 42 72 37 76 30L78 31C74 40 66 46 60 50C56 61 50 69 42 69C33 69 36 58 52 50L55 42C51 46 47 49 43 49C38 49 36 45 39 38L44 26C44 24 41 26 38 32ZM50 54C40 59 37 66 42 66C45 66 48 60 50 54Z" />
      <path d="M70 48L77 29C79 23 76 25 72 32L70 31C73 25 77 21 81 21C85 21 86 25 84 30C88 24 92 21 96 21C102 21 99 30 94 30C92 30 91 29 91 27C87 29 83 36 81 41L78 48Z" />
      <path d="M120 25L122 22L130 21L122 42C121 46 126 44 132 35L134 36C130 44 124 49 118 49C115 49 113 47 114 43C111 47 107 49 103 49C89 49 101 21 115 21C118 21 120 23 120 25ZM117 25C111 20 99 46 107 45C112 45 122 27 117 25Z" />
    </svg>
  );
}
