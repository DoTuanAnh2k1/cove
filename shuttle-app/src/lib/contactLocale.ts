/**
 * Where a direct chat's phone number points: country, flag and the IANA timezone that gives
 * the contact's local time. Works offline from the number's country calling code and, for
 * countries with several timezones, its area code. Never guesses from a numeric account id
 * that is not a phone number (Telegram user ids, Messenger PSIDs, Instagram ids).
 */
import { parsePhoneNumberFromString } from 'libphonenumber-js/max';
import { getCountry } from 'countries-and-timezones';
import type { Conversation } from '$lib/types';
import { phoneDigitsFromRemoteId } from '$lib/whatsappLinks';

export interface ContactLocale {
  /** ISO 3166-1 alpha-2 code, e.g. `QA`. */
  countryCode: string;
  country: string;
  flag: string;
  /** IANA timezone used for the contact's local clock. */
  timezone: string;
}

/** Countries with more than one IANA zone use this city's zone unless an area rule refines it. */
const COUNTRY_DEFAULT_ZONE: Record<string, string> = {
  AR: 'America/Argentina/Buenos_Aires',
  AU: 'Australia/Sydney',
  BR: 'America/Sao_Paulo',
  CA: 'America/Toronto',
  CD: 'Africa/Kinshasa',
  CL: 'America/Santiago',
  CN: 'Asia/Shanghai',
  CY: 'Asia/Nicosia',
  DE: 'Europe/Berlin',
  EC: 'America/Guayaquil',
  ES: 'Europe/Madrid',
  FM: 'Pacific/Kosrae',
  GL: 'America/Nuuk',
  ID: 'Asia/Jakarta',
  KI: 'Pacific/Tarawa',
  KZ: 'Asia/Almaty',
  MH: 'Pacific/Kwajalein',
  MN: 'Asia/Ulaanbaatar',
  MX: 'America/Mexico_City',
  MY: 'Asia/Kuala_Lumpur',
  NZ: 'Pacific/Auckland',
  PF: 'Pacific/Tahiti',
  PG: 'Pacific/Port_Moresby',
  PS: 'Asia/Gaza',
  PT: 'Europe/Lisbon',
  RU: 'Europe/Moscow',
  TF: 'Indian/Maldives',
  UA: 'Europe/Kyiv',
  UM: 'Pacific/Pago_Pago',
  US: 'America/New_York',
  UZ: 'Asia/Tashkent',
  VN: 'Asia/Ho_Chi_Minh',
};

const NANP_AREA_ZONES: Record<string, string> = {};
function addNanp(zone: string, codes: string): void {
  for (const code of codes.split(' ')) NANP_AREA_ZONES[code] = zone;
}

addNanp(
  'America/New_York',
  '202 203 207 212 215 220 223 227 229 231 234 239 240 248 252 260 267 269 272 276 283 301 302 304 305 313 315 317 321 329 330 332 336 339 347 351 352 363 380 386 401 404 407 410 413 419 423 434 440 443 445 463 470 475 478 484 502 508 513 516 517 518 540 551 561 567 570 571 574 585 586 603 606 607 609 610 614 616 617 631 640 646 667 678 680 681 689 703 704 706 716 717 718 724 727 732 734 740 743 754 757 762 765 770 772 774 781 786 802 803 804 810 813 814 828 835 839 843 845 848 854 856 857 859 860 862 864 865 878 904 908 910 912 914 917 919 929 934 937 941 943 947 948 954 959 973 978 980 984 989'
);

addNanp(
  'America/Chicago',
  '205 210 214 217 218 219 224 225 228 251 254 256 309 312 316 318 319 320 325 327 331 334 337 361 364 402 405 409 417 430 432 447 448 464 469 479 483 501 504 507 512 515 531 539 563 573 580 601 605 612 615 618 620 629 630 636 641 651 659 660 662 682 701 708 712 713 715 726 730 731 737 763 769 773 779 785 806 812 815 816 817 830 847 850 870 872 901 903 913 918 920 930 931 936 938 940 945 952 956 972 975 979 985'
);

addNanp('America/Denver', '208 303 307 385 406 435 505 575 719 720 801 915 970 983');
addNanp('America/Phoenix', '480 520 602 623 928');
addNanp('Pacific/Honolulu', '808');
addNanp('America/Anchorage', '907');
addNanp('Pacific/Guam', '671');
addNanp('Pacific/Pago_Pago', '684');
addNanp('America/Puerto_Rico', '340 787 939');
addNanp(
  'America/Los_Angeles',
  '206 209 213 253 279 310 323 360 408 415 424 425 442 458 503 509 510 530 541 559 562 564 619 626 627 628 650 657 661 669 702 707 714 725 747 760 775 805 818 820 831 840 858 909 916 925 949 951 971'
);
addNanp('America/Toronto', '226 249 289 343 365 416 437 519 548 613 647 705 742 753 807 905');
addNanp('America/Edmonton', '368 403 587 780 825');
addNanp('America/Winnipeg', '204 431 584');
addNanp('America/Regina', '306 474 639');
addNanp('America/Vancouver', '236 250 257 604 672 778');
addNanp('America/Halifax', '428 506 782 902');
addNanp('America/St_Johns', '709');
addNanp('America/Whitehorse', '867');

/** Timezone from a national significant number (no country code) for multi-zone countries. */
function zoneFromNational(countryCode: string, national: string): string | null {
  if (countryCode === 'US' || countryCode === 'CA') {
    return NANP_AREA_ZONES[national.slice(0, 3)] ?? null;
  }
  if (countryCode === 'AU') {
    const first = national[0];
    if (first === '2') return 'Australia/Sydney';
    if (first === '3') return 'Australia/Melbourne';
    if (first === '7') return 'Australia/Brisbane';
    if (first === '8') {
      const second = national[1];
      if (second === '9') return 'Australia/Darwin';
      if (second === '8') return 'Australia/Adelaide';
      return 'Australia/Perth';
    }
    return null;
  }
  if (countryCode === 'BR') {
    const ddd = national.slice(0, 2);
    if (/^(11|12|13|14|15|16|17|18|19|21|22|24|27|28|31|32|33|34|35|37|38|61|62|64)$/.test(ddd))
      return 'America/Sao_Paulo';
    if (ddd === '63') return 'America/Araguaina';
    if (ddd === '65' || ddd === '66') return 'America/Cuiaba';
    if (ddd === '67') return 'America/Campo_Grande';
    if (ddd === '68') return 'America/Rio_Branco';
    if (ddd === '69') return 'America/Porto_Velho';
    if (/^(71|73|74|75|77)$/.test(ddd)) return 'America/Bahia';
    if (/^(85|86|88|98|99)$/.test(ddd)) return 'America/Fortaleza';
    if (/^(81|82|83|84|87)$/.test(ddd)) return 'America/Recife';
    if (ddd === '79') return 'America/Maceio';
    if (/^(91|93|94|96)$/.test(ddd)) return 'America/Belem';
    if (ddd === '92' || ddd === '97') return 'America/Manaus';
    if (ddd === '95') return 'America/Boa_Vista';
    return null;
  }
  if (countryCode === 'MX') {
    const area = national.slice(0, 3);
    if (/^(661|664|665|686)$/.test(area)) return 'America/Tijuana';
    if (area === '656') return 'America/Ciudad_Juarez';
    if (/^(612|624|667|668|669)$/.test(area)) return 'America/Mazatlan';
    if (/^(614|621|625|627|629|635|636)$/.test(area)) return 'America/Chihuahua';
    if (/^(622|631|633|641|644|651|653|662)$/.test(area)) return 'America/Hermosillo';
    if (/^(984|998)$/.test(area)) return 'America/Cancun';
    if (/^(969|985|999)$/.test(area)) return 'America/Merida';
    return null;
  }
  if (countryCode === 'ID') {
    const first = national[0];
    if (first === '9') return 'Asia/Jayapura';
    if (first === '4') return 'Asia/Makassar';
    if (first === '5') return 'Asia/Pontianak';
    return 'Asia/Jakarta';
  }
  if (countryCode === 'RU') {
    const code = national.slice(0, 3);
    if (code === '401') return 'Europe/Kaliningrad';
    if (/^(341|342|343|347|351|353)$/.test(code)) return 'Asia/Yekaterinburg';
    if (code === '833') return 'Europe/Kirov';
    if (code === '844') return 'Europe/Volgograd';
    if (code === '845') return 'Europe/Saratov';
    if (/^(842|846|848)$/.test(code)) return 'Europe/Samara';
    if (code === '851') return 'Europe/Astrakhan';
    if (code === '381') return 'Asia/Omsk';
    if (code === '383') return 'Asia/Novosibirsk';
    if (code === '385' || code === '388') return 'Asia/Barnaul';
    if (code === '384') return 'Asia/Novokuznetsk';
    if (code === '382') return 'Asia/Tomsk';
    if (code === '391') return 'Asia/Krasnoyarsk';
    if (code === '395') return 'Asia/Irkutsk';
    if (code === '411') return 'Asia/Yakutsk';
    if (/^(421|423)$/.test(code)) return 'Asia/Vladivostok';
    if (code === '413') return 'Asia/Magadan';
    if (code === '415') return 'Asia/Kamchatka';
    if (code === '424') return 'Asia/Sakhalin';
    if (code === '427') return 'Asia/Anadyr';
    if (code === '302') return 'Asia/Chita';
    return null;
  }
  return null;
}

const regionNames = (() => {
  try {
    return new Intl.DisplayNames(['en'], { type: 'region' });
  } catch {
    return null;
  }
})();

function countryName(code: string): string {
  const localised = regionNames?.of(code);
  if (localised && localised !== code) return localised;
  return getCountry(code)?.name ?? code;
}

function flagFor(code: string): string {
  return [...code.toUpperCase()]
    .map((ch) => String.fromCodePoint(0x1f1e6 + ch.charCodeAt(0) - 65))
    .join('');
}

/** Country and local-time zone for an international phone number, or null if it is not one. */
export function localeFromPhoneNumber(raw: string | null | undefined): ContactLocale | null {
  if (!raw) return null;
  let digits = String(raw).replace(/\D/g, '');
  if (digits.startsWith('00')) digits = digits.slice(2);
  if (digits.length < 7 || digits.length > 15) return null;
  let parsed;
  try {
    parsed = parsePhoneNumberFromString(`+${digits}`);
  } catch {
    return null;
  }
  const countryCode = parsed?.country;
  if (!parsed || !countryCode) return null;
  const record = getCountry(countryCode);
  const zones = record?.timezones ?? [];
  const national = parsed.nationalNumber;
  const timezone =
    zoneFromNational(countryCode, national) ??
    COUNTRY_DEFAULT_ZONE[countryCode] ??
    zones[0] ??
    'UTC';
  return {
    countryCode,
    country: countryName(countryCode),
    flag: flagFor(countryCode),
    timezone,
  };
}

/**
 * The phone number of a direct chat when the connector actually stores one. Profile lookups
 * (WhatsApp LIDs, Signal, Telegram) win over the chat id; numeric network ids that are not
 * phone numbers are never treated as one.
 */
export function phoneForConversation(
  conv: Conversation | null | undefined,
  connectorId: string | null | undefined
): string | null {
  if (!conv || conv.conversation_type !== 'direct') return null;
  const profile = conv.metadata?.contact_profile as { phone?: unknown } | undefined;
  if (typeof profile?.phone === 'string' && profile.phone.trim()) return profile.phone.trim();
  if (connectorId === 'whatsapp') return phoneDigitsFromRemoteId(conv.remote_id);
  if (connectorId === 'signal') {
    const remote = (conv.remote_id ?? '').trim();
    if (/^\+\d[\d\s().-]{5,}$/.test(remote) || /^\d{7,15}$/.test(remote)) return remote;
  }
  return null;
}

/** The contact's clock as `HH:mm` / `h:mm AM` in their zone, following the app's 12/24h setting. */
export function formatContactTime(date: Date, timeZone: string, hour12: boolean): string {
  try {
    return date.toLocaleTimeString(undefined, {
      timeZone,
      hour: hour12 ? 'numeric' : '2-digit',
      minute: '2-digit',
      hour12,
    });
  } catch {
    return '';
  }
}
