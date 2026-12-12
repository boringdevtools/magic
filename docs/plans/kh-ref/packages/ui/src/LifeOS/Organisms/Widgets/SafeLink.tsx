import type { SafeUrl } from '@kaihuman/formats';
import type { ComponentChildren } from 'preact';

interface SafeLinkProps {
  /** Only a `SafeUrl` type-checks, so a plain string can never reach an `href`. `null` renders no link. */
  href: SafeUrl | null | undefined;
  children: ComponentChildren;
  className?: string;
  title?: string;
}

/** An outside link that opens in a new tab; without a safe URL its children show as plain text. */
export const SafeLink = ({ href, children, className, title }: SafeLinkProps) =>
  href ? (
    <a
      href={href}
      target="_blank"
      rel="noopener noreferrer"
      className={className}
      title={title}
      onClick={(e) => e.stopPropagation()}
    >
      {children}
    </a>
  ) : (
    <span className={className}>{children}</span>
  );
