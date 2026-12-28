interface PageHeaderProps {
  title: string;
  description?: string;
  children?: React.ReactNode;
  className?: string;
}

export function PageHeader({
  title,
  description,
  children,
  className,
}: PageHeaderProps) {
 return <header className={"rd-heading "+(className??"")}>
 <div><h1>{title}</h1>{description&&<p>{description}</p>}</div>
 {children&&<div className="flex flex-wrap items-center gap-2">{children}</div>}
 </header>
}
