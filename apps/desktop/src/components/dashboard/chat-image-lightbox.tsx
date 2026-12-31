import { Dialog, DialogContent, DialogTitle } from "@/components/ui/dialog";

export function ChatImageLightbox({ src, name, close }: { src: string; name: string; close: () => void }) {
  return <Dialog open onOpenChange={open => { if (!open) close(); }}>
    <DialogContent className="sc-lightbox" aria-describedby={undefined}>
      <DialogTitle className="sr-only">{name}</DialogTitle>
      <img src={src} alt={name} onClick={close}/>
    </DialogContent>
  </Dialog>;
}
