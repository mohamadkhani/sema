import { Component, signal } from "@angular/core";

export interface PanelRow {
  id: number;
  label: string;
}

@Component({
  selector: "app-panel",
})
export class PanelComponent {
  readonly title = signal("panel");
  private rows: PanelRow[] = [];

  track(_index: number, row: PanelRow): number {
    return row.id;
  }
}

export function selectRow<T extends PanelRow>(rows: T[], id: number): T | undefined {
  return rows.find((row) => row.id === id);
}
