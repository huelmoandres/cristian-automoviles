import { HandCoins } from "lucide-react";
import type { Installment } from "@/bindings/Installment";
import { Button } from "@/components/ui/button";
import { StatusBadge } from "@/components/ui/status-badge";
import { Table, TBody, TD, TH, THead, TR } from "@/components/ui/table";
import { LateFeeCell } from "@/features/collections/components/LateFeeCell";
import { INSTALLMENT_STATUS } from "@/lib/constants";
import { formatDate, formatMoney, plural } from "@/lib/format";
import { INSTALLMENT_STATUS_META } from "@/lib/labels";
import { cn } from "@/lib/utils";

export function InstallmentsTable({
  installments,
  currency,
  onPay,
}: {
  installments: Installment[];
  currency: string;
  onPay?: (installment: Installment) => void;
}) {
  // Collect the earliest unpaid installment first, including any remaining partial balance.
  const nextUnpaidId = installments.find((i) => i.paidAt == null)?.id;

  return (
    <Table>
      <THead>
        <tr>
          <TH className="w-14">N°</TH>
          <TH>Vencimiento</TH>
          <TH className="text-right">Importe original</TH>
          <TH className="text-right">Abonado</TH>
          <TH className="text-right">Saldo</TH>
          <TH>Estado</TH>
          <TH>Pagada el</TH>
          <TH className="text-right">Recargo</TH>
          {onPay && <TH />}
        </tr>
      </THead>
      <TBody>
        {installments.map((i) => {
          const overdue = i.status === INSTALLMENT_STATUS.OVERDUE;
          const remaining = i.remainingCents;
          const isPartial = i.paidAmountCents > 0 && remaining > 0;
          return (
            <TR key={i.id} className={cn(overdue && "bg-red-50/40")}>
              <TD className="font-medium">{i.number}</TD>
              <TD>
                {formatDate(i.dueDate)}
                {overdue && (
                  <span className="ml-2 text-xs text-red-600">
                    {plural(i.daysLate, "día", "días")}
                  </span>
                )}
              </TD>
              <TD className="text-right">{formatMoney(i.amountCents, currency)}</TD>
              <TD className="text-right text-slate-600">
                {formatMoney(i.paidAmountCents, currency)}
              </TD>
              <TD className="text-right font-medium">{formatMoney(remaining, currency)}</TD>
              <TD>
                <StatusBadge meta={INSTALLMENT_STATUS_META[i.status]} />
                {isPartial && <div className="mt-1 text-xs text-blue-700">Pago parcial</div>}
              </TD>
              <TD className="text-slate-600">
                {formatDate(i.paidAt)}
                {i.paidAt && i.paidAt < i.dueDate && (
                  <div className="text-xs text-green-700">Adelantada</div>
                )}
              </TD>
              <TD className="text-right">
                <LateFeeCell installment={i} currency={currency} />
              </TD>
              {onPay && (
                <TD className="text-right">
                  {i.id === nextUnpaidId && (
                    <Button size="sm" onClick={() => onPay(i)}>
                      <HandCoins /> Cobrar
                    </Button>
                  )}
                </TD>
              )}
            </TR>
          );
        })}
      </TBody>
    </Table>
  );
}
