export function PowerTestingMark({ size = 26 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 26 26" fill="none" aria-hidden="true">
      <path
        d="M13 2.25L22 5.75V12.5C22 17.85 18.1 22.15 13 23.75C7.9 22.15 4 17.85 4 12.5V5.75L13 2.25Z"
        fill="currentColor"
        fillOpacity="0.09"
        stroke="currentColor"
        strokeWidth="1.65"
        strokeLinejoin="round"
      />
      <path d="M14.1 6.75L9.35 13.4H13.15L11.85 19.25L16.85 12.15H13.05L14.1 6.75Z" fill="currentColor" />
      <circle cx="13" cy="3.6" r="0.9" fill="currentColor" fillOpacity="0.65" />
    </svg>
  );
}

export function T3raTechMark({ size = 72 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 112 122" fill="none" aria-hidden="true">
      <path d="M36 6H76V41H71.2V10.8H40.8V89.2H71.2V56H76V94H36V6Z" fill="currentColor" />
      <path d="M42.5 22H68V29.5H59V47.5H51.5V29.5H42.5V22Z" fill="currentColor" />
      <rect x="51.5" y="49.5" width="7.5" height="9.5" fill="currentColor" />
      <path d="M51 42H80.5V49.5H69.5V82H62V49.5H51V42Z" fill="currentColor" />
      <text
        x="56"
        y="114"
        textAnchor="middle"
        fill="currentColor"
        fontFamily="Plus Jakarta Sans, system-ui, sans-serif"
        fontWeight="700"
        fontSize="14.5"
        letterSpacing="1.4"
      >
        T∃RATECH
      </text>
    </svg>
  );
}
