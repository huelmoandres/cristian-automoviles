import type { Installment } from "@/bindings/Installment";
import { formatMoney } from "@/lib/format";

/** Show collected fees and any remaining fee suggested for payment today. */
export function LateFeeCell({
  installment,
  currency,
}: {
  installment: Pick<Installment, "lateFeeCents" | "pendingLateFeeCents">;
  currency: string;
}) {
  if (installment.lateFeeCents > 0) {
    return (
      <>
        <div>Cobrado: {formatMoney(installment.lateFeeCents, currency)}</div>
        {installment.pendingLateFeeCents > 0 && (
          <div className="text-xs text-red-600" title="Recargo pendiente si se paga hoy">
            Pendiente: +{formatMoney(installment.pendingLateFeeCents, currency)}
          </div>
        )}
      </>
    );
  }
  if (installment.pendingLateFeeCents > 0) {
    return (
      <span className="text-red-600" title="Recargo si se paga hoy">
        +{formatMoney(installment.pendingLateFeeCents, currency)}
      </span>
    );
  }
  return <span className="text-slate-400">—</span>;
}
